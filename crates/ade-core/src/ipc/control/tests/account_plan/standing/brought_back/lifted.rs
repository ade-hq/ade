//! The person lets an agent go on whose payer changed during its work (docs/contracts/accounts.md
//! 1.7): what the tab offers, what comes then, and when that word is over.
use super::{
    changed_payer::{By, asked_who, changed_row, later, reads, some_looks, starts},
    changed_wait::{at_rest, client_names, in_time, queued, still_open, waits},
    *,
};
use crate::{
    store::tasks::{Notice, PlainNotice},
    wire::tasks::{TaskHolder, TaskNotice, TaskNoticeEvent, TaskNoticeRun, TaskSubjectRef},
};

/// The window, with what it needs to offer the press.
async fn window(core: &Core) -> Client {
    let features = [FEATURES, &["letters_held", "unread_wait"]].concat();
    core.hello(core.owner_pid, None, &features).await.0
}

/// The agent's tab, as the window gets it.
pub(super) async fn tab(core: &Core, role: &Role) -> Value {
    let list = window(core).await.req("terminal.list", json!({})).await;
    let tabs = ok(&list)["terminals"].as_array().unwrap();
    let tab = tabs.iter().find(|tab| tab["id"] == role.terminal["id"]);
    tab.unwrap().clone()
}

/// Why it holds the letters.
pub(super) async fn held(core: &Core, role: &Role) -> Value {
    tab(core, role).await["letters_held"].clone()
}

pub(super) async fn press(core: &Core, role: &Role, held: &Value) -> Value {
    let args = json!({"terminal_id": role.terminal["id"], "id": held["id"]});
    window(core).await.req("agent.go_on", args).await
}

/// The sign-in in the folder is another one now, as far as its file shows.
pub(super) fn signs_in_anew(pair: &Pair, text: &str) {
    fs::write(pair.first.home.join(".credentials.json"), text).unwrap();
}

/// Events: the payer changes during the work and three letters come. The tab says since when and why
/// they wait. The person lets the agent go on, and all three come, each once. A second press of the
/// same button changes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_letters_come_once_after_the_person_lets_the_agent_go_on() {
    for by in [
        By::Settings(Names::Key),
        By::Settings(Names::Way),
        By::SignIn("api_key"),
        By::SignIn("oauth_token"),
    ] {
        let (core, vendor, mut owner, pair) = fixture().await;
        let Some(dialogue) = Dialogue::install(&core).await else {
            return;
        };
        let role = starts(&core, &mut owner, &pair, &dialogue).await;
        println!("{by:?}");
        assert_eq!(held(&core, &role).await, Value::Null, "on the plan");
        match by {
            By::Settings(names) => {
                names.written(&core, &pair.first);
            }
            By::SignIn(method) => *vendor.method.lock().unwrap() = Some(method),
        }
        later(&core, 2 * MINUTE);
        for _ in 0..3 {
            letter(&core, &pair, &role);
        }
        some_looks().await;
        assert_eq!(dialogue.told(), 0, "a letter began a turn on {by:?}");
        let why = held(&core, &role).await;
        assert!(why["paid_elsewhere"].is_object(), "why they wait: {why}");
        core.service().pty.reads_the_payer_again();
        some_looks().await;
        assert_eq!(held(&core, &role).await, why, "one change has one id");

        ok(&press(&core, &role, &why).await);
        is_told(&dialogue, 3).await;
        assert_eq!(held(&core, &role).await, Value::Null, "after the press");
        reads(&core, &role).await;
        let entry = changed_row(&core, &role).await;
        assert_eq!(entry, Value::Null, "the entry after the press");
        ok(&press(&core, &role, &why).await);
        some_looks().await;
        assert_eq!(dialogue.told(), 3, "a letter came twice");
        letter(&core, &pair, &role);
        is_told(&dialogue, 4).await;
    }
}

/// Events: the person let the agent go on while a key paid. The same sign-in is renewed: the client is
/// asked once more and the word stands. The plan pays again and then a key: the word is over, and the
/// tab has another reason with another id.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_word_is_over_once_the_plan_has_paid_again() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let role = starts(&core, &mut owner, &pair, &dialogue).await;
    *vendor.method.lock().unwrap() = Some("api_key");
    later(&core, 2 * MINUTE);
    letter(&core, &pair, &role);
    some_looks().await;
    let first = held(&core, &role).await;
    ok(&press(&core, &role, &first).await);
    is_told(&dialogue, 1).await;

    let before = asked_who(&vendor);
    let asked = || asked_who(&vendor) - before;
    if ade_platform::host_os() != ade_platform::HostOs::Macos {
        signs_in_anew(&pair, "{ }");
    }
    later(&core, 2 * MINUTE);
    letter(&core, &pair, &role);
    is_told(&dialogue, 2).await;
    // On macOS adehq does not see that somebody signed in. The question is still due there from the
    // time before the press, and the letter need not wait for it.
    wait("the question", || (asked() > 0).then_some(())).await;
    some_looks().await;
    assert_eq!(asked(), 1, "questions about the renewed sign-in");

    if ade_platform::host_os() != ade_platform::HostOs::Macos {
        signs_in_anew(&pair, "{  }");
    }
    later(&core, 2 * MINUTE);
    client_names(&vendor, &mut owner, &pair, "claude.ai").await;
    core.service().pty.reads_the_payer_again();
    letter(&core, &pair, &role);
    is_told(&dialogue, 3).await;

    *vendor.method.lock().unwrap() = Some("api_key");
    if ade_platform::host_os() != ade_platform::HostOs::Macos {
        signs_in_anew(&pair, "{   }");
    }
    later(&core, 2 * MINUTE);
    letter(&core, &pair, &role);
    some_looks().await;
    assert_eq!(dialogue.told(), 3, "the word outlived the plan");
    let next = held(&core, &role).await;
    assert!(next["id"].is_string(), "the next change: {next}");
    assert_ne!(next["id"], first["id"], "each change has its own id");
}

/// Events: the person let the agent go on while a key paid, and then the settings name another way to
/// pay. The word was for the key. The button that was shown for the key lets nothing through now.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_word_is_for_the_payer_that_the_person_was_shown() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let role = starts(&core, &mut owner, &pair, &dialogue).await;
    Names::Key.written(&core, &pair.first);
    later(&core, 2 * MINUTE);
    letter(&core, &pair, &role);
    some_looks().await;
    let key = held(&core, &role).await;
    Names::Way.written(&core, &pair.first);
    core.service().pty.reads_the_payer_again();
    let answer = press(&core, &role, &key).await;
    assert_eq!(
        answer["error"]["details"]["reason"], "payer_changed",
        "an old button: {answer}"
    );
    some_looks().await;
    assert_eq!(dialogue.told(), 0, "an old button let a letter through");

    let way = held(&core, &role).await;
    ok(&press(&core, &role, &way).await);
    is_told(&dialogue, 1).await;
    Names::Key.written(&core, &pair.first);
    core.service().pty.reads_the_payer_again();
    letter(&core, &pair, &role);
    some_looks().await;
    assert_eq!(dialogue.told(), 1, "the word went over to another payer");
}

/// Events: the client names a key, and the person lets the agent go on. Then a settings file names
/// another payer, while that key is still signed in. And the other way round: an address in the settings
/// first, and then the client names a key. Neither hides the other: each asks for a press of its own, and
/// after both the letters come.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_payer_of_the_settings_and_one_of_the_client_do_not_hide_each_other() {
    for client_first in [true, false] {
        println!("the client first {client_first}");
        let (core, vendor, mut owner, pair) = fixture().await;
        let Some(dialogue) = Dialogue::install(&core).await else {
            return;
        };
        let role = starts(&core, &mut owner, &pair, &dialogue).await;
        let names = if client_first {
            Names::KeyCommand
        } else {
            Names::Address
        };
        let mut file = None;
        for (told, client) in [(0, client_first), (1, !client_first)] {
            if client {
                client_names(&vendor, &mut owner, &pair, "api_key").await;
            } else {
                file = Some(names.written(&core, &pair.first));
            }
            later(&core, 2 * MINUTE);
            letter(&core, &pair, &role);
            some_looks().await;
            some_looks().await;
            assert_eq!(dialogue.told(), told, "one payer hides the other");
            let why = held(&core, &role).await;
            if client {
                assert_eq!(why["paid_elsewhere"], json!({"kind": "key"}), "{why}");
            } else {
                names.is_named(&why["paid_elsewhere"], file.as_ref().unwrap());
            }
            ok(&press(&core, &role, &why).await);
            is_told(&dialogue, told + 1).await;
        }
        letter(&core, &pair, &role);
        is_told(&dialogue, 3).await;
    }
}

/// Events: a key in the settings and a key that the client names and adehq stores, in both orders, for an
/// agent in a terminal with its wait open. The client's key first: the one in the settings holds the next
/// letter and is named. The one in the settings first: it stays seen, and the press for it covers the
/// client that names a key.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stored_key_does_not_hide_the_key_of_the_settings() {
    for client_first in [true, false] {
        println!("the client first {client_first}");
        let (core, vendor, mut owner, pair) = fixture().await;
        let role = at_rest(&core, &mut owner, &pair).await;
        let mut open = waits(&core, &role, 20_000).await;
        if client_first {
            client_names(&vendor, &mut owner, &pair, "api_key").await;
        } else {
            Names::Key.written(&core, &pair.first);
        }
        later(&core, 2 * MINUTE);
        letter(&core, &pair, &role);
        some_looks().await;
        assert!(still_open(&core, &role), "the first key holds nothing");
        let first = held(&core, &role).await;
        ok(&press(&core, &role, &first).await);
        let answer = in_time(&mut open, "the letter after the press").await;
        assert_eq!(ok(&answer)["state"], "met", "the first key: {answer}");
        wait("the first letter to be delivered", || {
            (queued(&core, &role) == 0).then_some(())
        })
        .await;

        let mut open = waits(&core, &role, 20_000).await;
        if !client_first {
            client_names(&vendor, &mut owner, &pair, "api_key").await;
            later(&core, 2 * MINUTE);
            letter(&core, &pair, &role);
            let answer = in_time(&mut open, "the letter that the press covers").await;
            assert_eq!(ok(&answer)["state"], "met", "the covered key: {answer}");
            continue;
        }
        let file = Names::Key.written(&core, &pair.first);
        later(&core, 2 * MINUTE);
        letter(&core, &pair, &role);
        some_looks().await;
        assert!(
            still_open(&core, &role),
            "the stored key hides the one in the settings"
        );
        assert_eq!(queued(&core, &role), 1, "the letter was handed over");
        let next = held(&core, &role).await;
        Names::Key.is_named(&next["paid_elsewhere"], &file);
        ok(&press(&core, &role, &next).await);
        let answer = in_time(&mut open, "the letter after the second press").await;
        assert_eq!(ok(&answer)["state"], "met", "both keys: {answer}");
    }
}

/// Events: the agent was started where the settings name a key, and the client says that it signed in
/// with one, which means the same. Its letters come. Then the settings name none any more and the client
/// still names a key. Nobody was asked about that one, so the next letter waits for the person.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_start_on_a_key_of_the_settings_is_no_word_for_the_one_of_the_client() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let file = Names::Key.written(&core, &pair.first);
    client_names(&vendor, &mut owner, &pair, "api_key").await;
    let role = at_rest(&core, &mut owner, &pair).await;
    let mut open = waits(&core, &role, 20_000).await;
    later(&core, 2 * MINUTE);
    letter(&core, &pair, &role);
    let answer = in_time(&mut open, "the letter on the key of the start").await;
    assert_eq!(ok(&answer)["state"], "met", "on both keys: {answer}");
    assert_eq!(held(&core, &role).await, Value::Null, "on both keys");
    wait("the first letter to be delivered", || {
        (queued(&core, &role) == 0).then_some(())
    })
    .await;

    let mut open = waits(&core, &role, 20_000).await;
    fs::remove_file(&file).unwrap();
    later(&core, 2 * MINUTE);
    letter(&core, &pair, &role);
    some_looks().await;
    assert!(
        still_open(&core, &role),
        "the key of the client passed for the one of the settings"
    );
    assert_eq!(queued(&core, &role), 1, "the letter was handed over");
    let next = held(&core, &role).await;
    let named = &next["paid_elsewhere"];
    assert_eq!(named["kind"], "key", "the key of the client: {next}");
    ok(&press(&core, &role, &next).await);
    let answer = in_time(&mut open, "the letter after the press").await;
    assert_eq!(ok(&answer)["state"], "met", "after the press: {answer}");
}

/// Events: the client does not say who pays, and the tab says so. Then somebody signs in with a key. The
/// person was asked about the sign-in before that, so the button of that line lets nothing through and
/// the line is gone. The client is asked about the new one, and names the key.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_on_silence_is_for_the_sign_in_that_was_asked_about() {
    if ade_platform::host_os() == ade_platform::HostOs::Macos {
        // The sign-in is in the keychain there, where adehq does not look.
        ade_platform::fixture_fs::left_out(
            "on macOS the client keeps the sign-in in the keychain, where adehq does not look",
        );
        return;
    }
    let (core, vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let role = starts(&core, &mut owner, &pair, &dialogue).await;
    *vendor.method.lock().unwrap() = Some("silent");
    later(&core, 2 * MINUTE);
    letter(&core, &pair, &role);
    let mut silent = Value::Null;
    for _ in 0..40 {
        silent = held(&core, &role).await;
        if silent.is_object() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(silent["id"].is_string(), "silence is not shown: {silent}");

    signs_in_anew(&pair, "{ }");
    let answer = press(&core, &role, &silent).await;
    assert_eq!(
        answer["error"]["details"]["reason"], "payer_changed",
        "a press for another sign-in: {answer}"
    );
    some_looks().await;
    some_looks().await;
    assert_eq!(
        dialogue.told(),
        0,
        "a letter on a sign-in that nobody knows"
    );
    let line = held(&core, &role).await;
    assert_eq!(line, Value::Null, "a line about a sign-in that is gone");

    *vendor.method.lock().unwrap() = Some("api_key");
    later(&core, 2 * MINUTE);
    let mut named = Value::Null;
    for _ in 0..40 {
        named = held(&core, &role).await;
        if named.is_object() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert_eq!(
        named["paid_elsewhere"]["kind"], "key",
        "the new one: {named}"
    );
    assert_eq!(dialogue.told(), 0, "a letter on the key");
}

/// Events: the client does not say who pays, and a letter waits. The tab says that nobody answered and
/// names no payer. The person lets the agent go on. Then the client names a key: that is a change of
/// its own, and the next letter waits.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_person_lets_the_agent_go_on_while_the_client_is_silent() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let role = starts(&core, &mut owner, &pair, &dialogue).await;
    *vendor.method.lock().unwrap() = Some("silent");
    later(&core, 2 * MINUTE);
    assert_eq!(held(&core, &role).await, Value::Null, "nobody was asked");
    let before = asked_who(&vendor);
    letter(&core, &pair, &role);
    wait("the question", || {
        (asked_who(&vendor) > before).then_some(())
    })
    .await;
    some_looks().await;
    assert_eq!(dialogue.told(), 0, "a letter began a turn on silence");
    let silent = held(&core, &role).await;
    assert!(silent["id"].is_string(), "silence is not shown: {silent}");
    assert_eq!(silent["paid_elsewhere"], Value::Null, "{silent}");
    let entry = changed_row(&core, &role).await;
    assert_eq!(entry, Value::Null, "a row while the client is silent");

    ok(&press(&core, &role, &silent).await);
    is_told(&dialogue, 1).await;
    println!("the letter came after the press");
    *vendor.method.lock().unwrap() = Some("api_key");
    later(&core, 2 * MINUTE);
    // Whether this one still comes depends on which is first, the letter or the client's answer.
    letter(&core, &pair, &role);
    let mut named = Value::Null;
    for _ in 0..40 {
        named = held(&core, &role).await;
        if named["paid_elsewhere"].is_object() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    println!("told {}, held {named}", dialogue.told());
    assert_eq!(named["paid_elsewhere"]["kind"], "key", "{named}");
    assert_ne!(named["id"], silent["id"], "the key is the silence");
    let told = dialogue.told();
    letter(&core, &pair, &role);
    some_looks().await;
    assert_eq!(dialogue.told(), told, "a letter on a key that is known now");
}

/// Events: an agent in a terminal keeps its wait open, a key pays, and three letters come. The person
/// lets the agent go on, and the same wait hands all three over at once, in the order they were
/// written.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_wait_hands_over_all_in_order_after_the_press() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = at_rest(&core, &mut owner, &pair).await;
    let mut open = waits(&core, &role, 20_000).await;
    *vendor.method.lock().unwrap() = Some("api_key");
    later(&core, 2 * MINUTE);
    for _ in 0..3 {
        letter(&core, &pair, &role);
    }
    some_looks().await;
    assert!(still_open(&core, &role), "the wait ended before the press");
    let why = held(&core, &role).await;
    ok(&press(&core, &role, &why).await);
    let answer = in_time(&mut open, "what waited, after the press").await;
    let met = ok(&answer);
    assert_eq!(met["state"], "met", "after the press: {answer}");
    let came: Vec<_> = met["messages"].as_array().unwrap().iter().collect();
    let came: Vec<_> = came.iter().map(|one| one["id"].as_str().unwrap()).collect();
    assert_eq!(came.len(), 3, "{answer}");
    assert!(came.is_sorted(), "out of order: {came:?}");
    wait("the letters to be delivered", || {
        (queued(&core, &role) == 0).then_some(())
    })
    .await;
}

/// The person starts the agent's session again on the same account, and it stands there at rest.
async fn started_again(core: &Core, owner: &mut Client, pair: &Pair, role: &Role) -> Role {
    let args = json!({"role_id": role.id, "expect_generation": role.terminal["generation"],
        "session": "resume", "account_id": pair.first.id});
    let answer = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    let terminal = ok(&answer)["terminal"].clone();
    let launch = last_launch(core);
    assert_eq!(launch.session, role.launch.session, "the same conversation");
    let mut peer = verified_claude(core, &terminal, &launch, true).await;
    idle(core, &mut peer, &terminal, &launch).await;
    Role {
        id: role.id.clone(),
        terminal,
        launch,
        peer,
    }
}

/// Events: a key pays, the person lets the agent go on, and its letter comes. The person stops the
/// agent and starts it again on the same account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_word_ends_with_the_session() {
    the_word_ends(Ends::Stopped).await;
}

/// The same where adehq itself is started again in between.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_word_ends_with_a_restart_of_adehq() {
    the_word_ends(Ends::WithAdehq).await;
}

/// The same where adehq is started again and brings the agent back by itself. It does that only while
/// the plan pays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_word_ends_where_adehq_brings_the_agent_back() {
    the_word_ends(Ends::BroughtBack).await;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ends {
    Stopped,
    WithAdehq,
    BroughtBack,
}

/// adehq has started, and takes the agent back into its session.
async fn comes_back(core: &Core, owner: &mut Client, pair: &Pair, role: &Role) -> Role {
    let launch = last_launch(core);
    assert_eq!(launch.session, role.launch.session, "the same conversation");
    let generation = role.terminal["generation"].as_u64().unwrap() + 1;
    let terminal = json!({"id": role.terminal["id"], "generation": generation});
    let mut peer = verified_claude(core, &terminal, &launch, true).await;
    let started = json!({"role": {"id": role.id}});
    wait_recovery(owner, &pair.project, &started, "recovered").await;
    idle(core, &mut peer, &terminal, &launch).await;
    Role {
        id: role.id.clone(),
        terminal,
        launch,
        peer,
    }
}

/// Where the key still pays at the second start, that start is the person's word for it, and the next
/// letter comes. Where the plan pays again, nothing is left of the first word: the same key a moment
/// later holds the next letter, and the button of the first session lets nothing through.
async fn the_word_ends(how: Ends) {
    let still: &[bool] = match how {
        Ends::BroughtBack => &[false],
        _ => &[true, false],
    };
    for &pays_still in still {
        println!("the key pays still {pays_still}");
        let recovers = "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\n";
        let (mut core, _vendor, mut owner, pair) = with_pair(looks_often(recovers)).await;
        let role = at_rest(&core, &mut owner, &pair).await;
        let mut open = waits(&core, &role, 20_000).await;
        let file = Names::Key.written(&core, &pair.first);
        later(&core, 2 * MINUTE);
        letter(&core, &pair, &role);
        some_looks().await;
        let first = held(&core, &role).await;
        assert!(
            first["paid_elsewhere"].is_object(),
            "the first key: {first}"
        );
        ok(&press(&core, &role, &first).await);
        let answer = in_time(&mut open, "the letter after the press").await;
        assert_eq!(ok(&answer)["state"], "met", "after the press: {answer}");
        wait("the first letter to be delivered", || {
            (queued(&core, &role) == 0).then_some(())
        })
        .await;
        // One that it has not confirmed comes again to its next session.
        let read = json!({"message_ids": [ok(&answer)["messages"][0]["id"]]});
        let (mut agent, _) = core.capability(&role.launch).await;
        ok(&agent.req("mail.ack", read).await);
        drop((open, agent));

        if how == Ends::BroughtBack {
            reboot_policy(&mut owner, &json!({"role": {"id": role.id}})).await;
            // The next thing is the restart, and it finds the plan.
            fs::remove_file(&file).unwrap();
        }
        if how == Ends::Stopped {
            let end = json!({"role_id": role.id, "expect_generation": role.terminal["generation"],
                "grace_ms": 0});
            ok(&owner.mutation("agent.stop", end, Uuid::now_v7()).await);
        } else {
            drop(owner);
            core.restart();
            owner = core.owner().await;
        }
        let role = if how == Ends::BroughtBack {
            comes_back(&core, &mut owner, &pair, &role).await
        } else {
            // Nobody looks at who pays while no session is there.
            if !pays_still {
                fs::remove_file(&file).unwrap();
            }
            started_again(&core, &mut owner, &pair, &role).await
        };
        let mut open = waits(&core, &role, 20_000).await;
        if !pays_still {
            assert_eq!(held(&core, &role).await, Value::Null, "on the plan again");
            Names::Key.written(&core, &pair.first);
        }
        later(&core, 2 * MINUTE);
        letter(&core, &pair, &role);
        if pays_still {
            let answer = in_time(&mut open, "the letter on the key of the start").await;
            assert_eq!(
                ok(&answer)["state"],
                "met",
                "the key of the start: {answer}"
            );
            assert_eq!(
                held(&core, &role).await,
                Value::Null,
                "the key of the start"
            );
            continue;
        }
        some_looks().await;
        assert!(still_open(&core, &role), "the word outlived its session");
        assert_eq!(queued(&core, &role), 1, "the letter was handed over");
        let next = held(&core, &role).await;
        assert!(next["paid_elsewhere"].is_object(), "the next key: {next}");
        assert_ne!(next["id"], first["id"], "each session has its own id");
        let old = press(&core, &role, &first).await;
        assert_eq!(old["error"]["code"], "conflict", "the old button: {old}");
        some_looks().await;
        assert!(still_open(&core, &role), "the old button let it through");
        ok(&press(&core, &role, &next).await);
        let answer = in_time(&mut open, "the letter after the second press").await;
        assert_eq!(ok(&answer)["state"], "met", "the second press: {answer}");
    }
}

/// What the core tells the agent of its own accord: a return, or the end of a run of CI.
fn event(core: &Core, pair: &Pair, role: &Role, event: TaskNoticeEvent, run: Option<u64>) {
    let head = "a".repeat(40);
    let notice = PlainNotice {
        project_id: pair.project.clone(),
        task_id: None,
        at: now(),
        notice: Notice {
            to: Some(TaskHolder::Role {
                role_id: role.id.as_str().unwrap().into(),
            }),
            text: format!("{event:?} {run:?}"),
            event_index: 0,
            data: TaskNotice {
                queued_dispatch_id: None,
                error: None,
                subject: Some(TaskSubjectRef::Commit { head }),
                message_id: None,
                event,
                n: None,
                assignment_id: None,
                receipt_id: None,
                result: None,
                run: run.map(|id| TaskNoticeRun { id, attempt: 1 }),
            },
        },
    };
    let store = store(core);
    let notice = Change::PutPlainNotice(&notice);
    store.lock().unwrap().apply(&[notice]).unwrap();
}

/// Events: an agent keeps its wait open, a key pays, and three things happen that end such a wait: a
/// return, a red run of CI and a green one after it. The person lets the agent go on, and the same
/// wait hands all three over, in their order and each once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn held_events_come_once_and_in_order_after_the_lift() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = at_rest(&core, &mut owner, &pair).await;
    let mut open = waits(&core, &role, 20_000).await;
    *vendor.method.lock().unwrap() = Some("api_key");
    later(&core, 2 * MINUTE);
    event(&core, &pair, &role, TaskNoticeEvent::HandIn, None);
    event(&core, &pair, &role, TaskNoticeEvent::CiFinal, Some(1));
    event(&core, &pair, &role, TaskNoticeEvent::CiFinal, Some(2));
    some_looks().await;
    assert!(still_open(&core, &role), "the wait handed an event over");
    assert_eq!(queued(&core, &role), 3, "an event was taken");

    let why = held(&core, &role).await;
    ok(&press(&core, &role, &why).await);
    let answer = in_time(&mut open, "what waited, after the press").await;
    let came = ok(&answer)["messages"].as_array().unwrap().iter();
    let came: Vec<_> = came
        .map(|one| {
            (
                one["notice"]["event"].clone(),
                one["notice"]["run"]["id"].clone(),
            )
        })
        .collect();
    let due = [
        (json!("hand_in"), Value::Null),
        (json!("ci_final"), json!(1)),
        (json!("ci_final"), json!(2)),
    ];
    assert_eq!(came, due, "after the press: {answer}");
    let given = "SELECT count(*) FROM messages WHERE to_role_id = ?1 AND deliveries = 1";
    wait("each event to be delivered once", || {
        let row = (core.db()).query_row(given, [role.id.as_str()], |row| row.get::<_, i64>(0));
        (row.unwrap() == 3).then_some(())
    })
    .await;
    let again = waits(&core, &role, 1_000).await.read().await;
    assert_eq!(ok(&again)["state"], "timeout", "a second time: {again}");
}

/// Events: the client does not say who pays, and the agent waits for the word that a message has come.
/// No letter is there, and the tab still says that something waits, as long as the wait is open. The
/// person lets the agent go on, and the word comes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_tab_says_that_an_event_waits_without_a_letter() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = at_rest(&core, &mut owner, &pair).await;
    letter(&core, &pair, &role);
    let (mut agent, _) = core.capability(&role.launch).await;
    let inbox = agent.req("mail.inbox", json!({})).await;
    let message = ok(&inbox)["messages"][0]["id"].clone();
    *vendor.method.lock().unwrap() = Some("silent");
    later(&core, 2 * MINUTE);
    let args = json!({"for": [{"kind": "delivered", "message_id": message}], "wait_ms": 20_000});
    let request = json!({"t": "req", "id": 7, "op": "event.wait", "args": args});

    for lifted in [false, true] {
        let (mut waiter, _) = core.capability(&role.launch).await;
        waiter.send(&request).await;
        let mut now = Value::Null;
        for _ in 0..40 {
            now = tab(&core, &role).await;
            if now["letters_held"].is_object() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        assert_eq!(now["unread_mail"], Value::Null, "a letter is there: {now}");
        let why = now["letters_held"].clone();
        assert!(why["id"].is_string(), "nothing says that an event waits");
        assert_eq!(why["paid_elsewhere"], Value::Null, "{why}");
        if lifted {
            ok(&press(&core, &role, &why).await);
            let answer = in_time(&mut waiter, "the word, after the press").await;
            assert_eq!(ok(&answer)["state"], "met", "after the press: {answer}");
        } else {
            drop(waiter);
        }
        let mut left = why;
        for _ in 0..40 {
            left = held(&core, &role).await;
            if left.is_null() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        assert_eq!(left, Value::Null, "the line outlived the wait");
    }
}

/// Events: the turn is over, a command of the agent's own goes on, and another payer comes. adehq
/// cannot hold the turn that the end of the command begins, so the tab names both.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_command_of_the_agent_is_named_beside_another_payer() {
    let all = [Names::Key, Names::Way].into_iter();
    for (names, with_a_letter) in all.flat_map(|names| [(names, false), (names, true)]) {
        let (core, _vendor, mut owner, pair) = fixture().await;
        let mut role = at_rest(&core, &mut owner, &pair).await;
        role.reports("UserPromptSubmit", json!({"prompt": "Build it"}))
            .await;
        wait("the turn", || {
            (role.state(&core) == "running").then_some(())
        })
        .await;
        let build = json!({"id": "b1", "type": "shell", "status": "running", "command": "make"});
        let left = json!({"background_tasks": [build], "session_crons": []});
        role.reports("Stop", left).await;
        wait("the end of the turn", || {
            (role.state(&core) == "waiting_input").then_some(())
        })
        .await;
        let _open = match with_a_letter {
            true => Some(waits(&core, &role, 20_000).await),
            false => None,
        };
        println!("{names:?}, a letter {with_a_letter}");
        let before = tab(&core, &role).await;
        assert_eq!(before["background"]["kind"], "command", "on the plan");
        assert_eq!(before["letters_held"], Value::Null, "on the plan");

        names.written(&core, &pair.first);
        later(&core, 2 * MINUTE);
        if with_a_letter {
            // It is held from this moment on, whatever the tab says yet.
            letter(&core, &pair, &role);
        }
        // Without a letter the core notices the payer by its own look at the tab, once a second.
        let mut now = tab(&core, &role).await;
        println!("at once: {}, {}", now["letters_held"], now["waits"]);
        for _ in 0..40 {
            now = tab(&core, &role).await;
            if now["letters_held"].is_object() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let payer = &now["letters_held"]["paid_elsewhere"];
        assert!(payer.is_object(), "nobody noticed the payer: {now}");
        assert_eq!(
            now["background"], before["background"],
            "its command beside the payer"
        );
        let entry = changed_row(&core, &role).await;
        assert_eq!(entry["reason"], "payer_changed", "{entry}");
        assert_eq!(still_open(&core, &role), with_a_letter, "the open wait");
        let waiting = i64::from(with_a_letter);
        assert_eq!(queued(&core, &role), waiting, "the letter was handed over");
    }
}

/// The letter in the list that its sender reads.
pub(super) async fn listed(sender: &mut Client, pair: &Pair, letter: &Value) -> Value {
    let list = (sender.req("mail.list", json!({"project_id": pair.project}))).await;
    let letters = ok(&list)["messages"].as_array().unwrap();
    let found = letters.iter().find(|one| one["id"] == *letter);
    found.unwrap()["delivery"].clone()
}

/// A task whose lead this one is: the owner's task goes to the live lead of a project without a PM.
async fn led_by(owner: &mut Client, pair: &Pair, lead: &Value) -> Value {
    let task = json!({"project_id": pair.project, "title": "A page", "kind": "routine"});
    let created = owner.mutation("task.create", task, Uuid::now_v7()).await;
    let task = &ok(&created)["task"];
    let holder = &task["holder"];
    assert_eq!(holder["holder"]["role_id"], lead["role"]["id"], "{created}");
    assert_eq!(holder["purpose"], "lead", "{created}");
    task["id"].clone()
}

/// Events: another payer comes during the work of an agent, or its client does not say who pays, and a
/// lead writes to it and gives it a task. The answers and the lead's list say why both wait, and name
/// neither file nor account. The person lets the agent go on, and nothing waits any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_sender_reads_that_its_letter_waits_and_why() {
    for (by, why) in [
        (By::Settings(Names::Key), "key"),
        (By::Settings(Names::Way), "unknown"),
        (By::SignIn("api_key"), "key"),
        (By::SignIn("silent"), "unknown"),
    ] {
        let (core, vendor, mut owner, pair) = fixture().await;
        let (lead, launch) = core
            .launch(&mut owner, &pair.project, &pair.first.id, "lead", "lead")
            .await;
        let Some(dialogue) = Dialogue::install(&core).await else {
            return;
        };
        let role = starts(&core, &mut owner, &pair, &dialogue).await;
        println!("{by:?}");
        let to = json!({"kind": "role", "role_id": role.id});
        let task = led_by(&mut owner, &pair, &lead).await;
        let (mut lead, _) = core.capability(&launch).await;
        let letter = json!({"project_id": pair.project, "to": to, "text": "Read the page"});
        let sent = (lead.mutation("mail.send", letter.clone(), Uuid::now_v7())).await;
        let on_the_plan = &ok(&sent)["message"]["delivery"];
        assert_eq!(on_the_plan["kept"], Value::Null, "on the plan: {sent}");
        is_told(&dialogue, 1).await;
        rests(&core, &role).await;

        match by {
            By::Settings(names) => {
                names.written(&core, &pair.first);
            }
            By::SignIn(method) => *vendor.method.lock().unwrap() = Some(method),
        }
        later(&core, 2 * MINUTE);
        let sent = (lead.mutation("mail.send", letter, Uuid::now_v7())).await;
        let message = ok(&sent)["message"].clone();
        assert_eq!(message["delivery"]["kept"], why, "why the letter waits");
        some_looks().await;
        let waiting = listed(&mut lead, &pair, &message["id"]).await;
        assert_eq!(waiting["state"], "queued", "{waiting}");
        assert_eq!(waiting["kept"], why, "why the letter waits, in the list");
        let work = json!({"task_id": task, "to": to, "purpose": "work", "note": "Do it"});
        let given = lead.mutation("task.dispatch", work, Uuid::now_v7()).await;
        let result = ok(&given);
        assert!(result["queued_dispatch"].is_null(), "a start: {given}");
        assert_eq!(result["unread_dispatch"]["kept"], why, "why the task waits");
        assert!(!format!("{sent}{waiting}{given}").contains(".json"));
        assert_eq!(dialogue.told(), 1, "something began a turn");

        let shown = held(&core, &role).await;
        ok(&press(&core, &role, &shown).await);
        is_told(&dialogue, 3).await;
        reads(&core, &role).await;
        let taken = listed(&mut lead, &pair, &message["id"]).await;
        assert_ne!(taken["state"], "queued", "{taken}");
        assert_eq!(taken["kept"], Value::Null, "after the press: {taken}");
    }
}

/// The agent has read its letter, and its turn is over.
async fn rests(core: &Core, role: &Role) {
    reads(core, role).await;
    turn_ends(core, role).await;
}

async fn turn_ends(core: &Core, role: &Role) {
    let service = core.service();
    let terminal = role.terminal["id"].as_str().unwrap();
    let generation = role.terminal["generation"].as_u64().unwrap();
    wait("the end of the turn", || {
        let store = store(core);
        let store = store.lock().unwrap();
        let runs = service.pty.turn_runs(&store, (terminal, generation));
        drop(store);
        (!runs).then_some(())
    })
    .await;
}

/// The agent has had a letter and stands. Its client has not said for a while who pays.
async fn stands_unasked(core: &Core, owner: &mut Client, pair: &Pair, dialogue: &Dialogue) -> Role {
    let role = starts(core, owner, pair, dialogue).await;
    letter(core, pair, &role);
    is_told(dialogue, 1).await;
    rests(core, &role).await;
    later(core, 2 * MINUTE);
    role
}

/// The client takes its time over the question who is signed in, until this is sent.
pub(super) fn takes_long(vendor: &Arc<Vendor>) -> mpsc::Sender<Option<&'static str>> {
    let (holds, held) = mpsc::channel();
    let (answers, answer) = mpsc::channel();
    let vendor = vendor.clone();
    thread::spawn(move || {
        let mut method = vendor.method.lock().unwrap();
        holds.send(()).unwrap();
        if let Ok(says) = answer.recv() {
            *method = says;
        }
    });
    held.recv().unwrap();
    answers
}

fn a_letter(pair: &Pair, role: &Role) -> Value {
    json!({"project_id": pair.project, "text": "Read the page",
        "to": {"kind": "role", "role_id": role.id}})
}

/// Sends the letter and leaves its answer to come.
async fn sends(client: &mut Client, letter: &Value, op_id: Uuid) -> u32 {
    client.id += 1;
    let request = json!({"t": "req", "id": client.id, "op": "mail.send", "op_id": op_id,
        "args": letter});
    client.send(&request).await;
    client.id
}

async fn watches(core: &Core) -> Client {
    let mut watcher = window(core).await;
    let topics = json!({"topics": ["tasks"]});
    ok(&watcher.req("events.subscribe", topics).await);
    watcher
}

/// Adds why each letter waited by what the window hears, up to this.
async fn hears(watcher: &mut Client, said: &mut Vec<Value>, last: impl Fn(&Value) -> bool) {
    loop {
        let event = in_time(watcher, "the news of the letter").await;
        let told = &event["data"]["message"];
        if event["name"] != "mail.updated" || told["text"] != "Read the page" {
            continue;
        }
        println!("{event}");
        said.push(told["delivery"]["kept"].clone());
        if last(&told["delivery"]) {
            return;
        }
    }
}

/// Event: a letter is written to an agent at rest whose client has not said for a while who pays. The
/// client answers at once. The sender hears what became of the letter, and nobody ever hears that
/// adehq was asking.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quick_answer_shows_nobody_that_adehq_was_asking() {
    for (method, why) in [
        ("claude.ai", Value::Null),
        ("api_key", json!("key")),
        ("silent", json!("unknown")),
    ] {
        let (core, vendor, mut owner, pair) = fixture().await;
        let Some(dialogue) = Dialogue::install(&core).await else {
            return;
        };
        let role = stands_unasked(&core, &mut owner, &pair, &dialogue).await;
        println!("{method}");
        *vendor.method.lock().unwrap() = Some(method);
        let mut watcher = watches(&core).await;

        let letter = a_letter(&pair, &role);
        let sent = (owner.mutation("mail.send", letter, Uuid::now_v7())).await;
        let message = &ok(&sent)["message"];
        assert_eq!(message["delivery"]["kept"], why, "what became of it");
        if why.is_null() {
            is_told(&dialogue, 2).await;
            reads(&core, &role).await;
        }
        let mut said = Vec::new();
        hears(&mut watcher, &mut said, |delivery| {
            delivery["state"] != "queued" || !why.is_null() && delivery["kept"] == why
        })
        .await;
        assert!(
            !said.contains(&json!("asking")),
            "the line flashed: {said:?}"
        );
        let now = listed(&mut owner, &pair, &message["id"]).await;
        assert_eq!(now["kept"], why, "{now}");
        assert_eq!(dialogue.told(), if why.is_null() { 2 } else { 1 });
    }
}

/// Events: the same letter, and the client takes its time. The sender's other requests are answered
/// meanwhile. After three seconds it hears that adehq is asking, and whoever watches the letters hears
/// it once. Then the client answers, and the letter goes, or the reason takes that place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_three_seconds_the_letter_says_once_that_adehq_is_asking() {
    for (method, why) in [("claude.ai", Value::Null), ("api_key", json!("key"))] {
        let (core, vendor, mut owner, pair) = fixture().await;
        let Some(dialogue) = Dialogue::install(&core).await else {
            return;
        };
        let role = stands_unasked(&core, &mut owner, &pair, &dialogue).await;
        println!("{method}");
        let mut watcher = watches(&core).await;
        let answers = takes_long(&vendor);

        let begun = Instant::now();
        let id = sends(&mut owner, &a_letter(&pair, &role), Uuid::now_v7()).await;
        owner.id += 1;
        let other = json!({"t": "req", "id": owner.id, "op": "terminal.list", "args": {}});
        owner.send(&other).await;
        let next = owner.read().await;
        assert_eq!(next["id"], other["id"], "the other request comes first");
        ok(&next);
        let sent = owner.read().await;
        assert_eq!(sent["id"], id, "{sent}");
        assert!(begun.elapsed() >= Duration::from_secs(3), "before its time");
        let message = &ok(&sent)["message"];
        assert_eq!(message["delivery"]["kept"], "asking", "the answer");
        let mut said = Vec::new();
        hears(&mut watcher, &mut said, |delivery| {
            delivery["kept"] == "asking"
        })
        .await;
        assert_eq!(said[0], Value::Null, "an ordinary letter first: {said:?}");

        some_looks().await;
        answers.send(Some(method)).unwrap();
        if why.is_null() {
            is_told(&dialogue, 2).await;
            reads(&core, &role).await;
        }
        hears(&mut watcher, &mut said, |delivery| {
            delivery["state"] != "queued" || !why.is_null() && delivery["kept"] == why
        })
        .await;
        let asking = said.iter().filter(|kept| **kept == "asking").count();
        assert_eq!(asking, 1, "how often it was said: {said:?}");
        let now = listed(&mut owner, &pair, &message["id"]).await;
        assert_eq!(now["kept"], why, "{now}");
        assert_eq!(dialogue.told(), if why.is_null() { 2 } else { 1 });
    }
}

/// Event: the agent was told of a letter on the plan and has not read it, and the client's last word
/// grows old. Nobody asks the client for that letter any more, and nothing says so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_that_was_told_and_not_read_says_nothing_of_a_question() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let role = starts(&core, &mut owner, &pair, &dialogue).await;
    let letter = a_letter(&pair, &role);
    let sent = owner.mutation("mail.send", letter, Uuid::now_v7()).await;
    let message = &ok(&sent)["message"];
    is_told(&dialogue, 1).await;
    turn_ends(&core, &role).await;
    let before = asked_who(&vendor);
    later(&core, 2 * MINUTE);
    // Longer than a client may take before a letter says so.
    tokio::time::sleep(Duration::from_secs(4)).await;
    let now = listed(&mut owner, &pair, &message["id"]).await;
    assert_eq!(now["state"], "queued", "the scene: {now}");
    assert_eq!(now["kept"], Value::Null, "a question nobody asks: {now}");
    assert_eq!(asked_who(&vendor), before, "questions");
    assert_eq!(dialogue.told(), 1, "the letter was told twice");
}

/// Events: the sender's connection is cut while its answer waits for the client, and the sender asks
/// for the same thing again. The letter is there once and comes once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_cut_during_the_question_neither_loses_nor_doubles_the_letter() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let role = stands_unasked(&core, &mut owner, &pair, &dialogue).await;
    let answers = takes_long(&vendor);
    let (letter, op_id) = (a_letter(&pair, &role), Uuid::now_v7());
    let mut cut = window(&core).await;
    sends(&mut cut, &letter, op_id).await;
    wait("the stored letter", || {
        (queued(&core, &role) == 1).then_some(())
    })
    .await;
    drop(cut);

    let again = owner.mutation("mail.send", letter.clone(), op_id).await;
    let first = ok(&again)["message"].clone();
    assert_eq!(first["delivery"]["kept"], "asking", "the second try");
    assert_eq!(queued(&core, &role), 1, "the letter is there twice");
    answers.send(None).unwrap();
    is_told(&dialogue, 2).await;
    rests(&core, &role).await;
    let again = owner.mutation("mail.send", letter, op_id).await;
    assert_eq!(ok(&again)["message"]["id"], first["id"]);
    some_looks().await;
    assert_eq!(dialogue.told(), 2, "the letter came twice");
}

/// Event: a lead gives a task to such an agent. The answer waits for the client in the same way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whoever_gives_a_task_hears_what_became_of_it() {
    for (method, why) in [
        (Some("claude.ai"), Value::Null),
        (Some("api_key"), json!("key")),
        (None, json!("asking")),
    ] {
        let (core, vendor, mut owner, pair) = fixture().await;
        let (lead, launch) = core
            .launch(&mut owner, &pair.project, &pair.first.id, "lead", "lead")
            .await;
        let Some(dialogue) = Dialogue::install(&core).await else {
            return;
        };
        let role = stands_unasked(&core, &mut owner, &pair, &dialogue).await;
        let task = led_by(&mut owner, &pair, &lead).await;
        let (mut lead, _) = core.capability(&launch).await;
        println!("{method:?}");
        let answers = takes_long(&vendor);
        if method.is_some() {
            answers.send(method).unwrap();
        }
        let work = json!({"task_id": task, "purpose": "work", "note": "Do it",
            "to": {"kind": "role", "role_id": role.id}});
        let given = lead.mutation("task.dispatch", work, Uuid::now_v7()).await;
        let result = ok(&given);
        assert_eq!(result["unread_dispatch"]["kept"], why, "why it waits");
        assert!(result["queued_dispatch"].is_null(), "a start: {given}");
        assert!(result["assignment_id"].is_string(), "{given}");
        if why.is_null() {
            assert!(result["unread_dispatch"].is_null(), "{given}");
            is_told(&dialogue, 2).await;
        } else {
            assert_eq!(dialogue.told(), 1, "something began a turn");
        }
        drop(answers);
    }
}
