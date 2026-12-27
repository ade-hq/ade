//! The person lets an agent go on whose payer changed during its work (docs/contracts/accounts.md
//! 1.7): what the tab offers, what comes then, and when that word is over.
use super::{
    changed_payer::{By, asked_who, changed_row, later, some_looks, starts},
    changed_wait::{at_rest, client_names, queued, still_open, waits},
    *,
};

/// The window, with what it needs to offer the press.
async fn window(core: &Core) -> Client {
    let features = [FEATURES, &["letters_held", "unread_wait"]].concat();
    core.hello(core.owner_pid, None, &features).await.0
}

/// The agent's tab, as the window gets it.
async fn tab(core: &Core, role: &Role) -> Value {
    let list = window(core).await.req("terminal.list", json!({})).await;
    let tabs = ok(&list)["terminals"].as_array().unwrap();
    let tab = tabs.iter().find(|tab| tab["id"] == role.terminal["id"]);
    tab.unwrap().clone()
}

/// Why it holds the letters.
async fn held(core: &Core, role: &Role) -> Value {
    tab(core, role).await["letters_held"].clone()
}

async fn press(core: &Core, role: &Role, held: &Value) -> Value {
    let args = json!({"terminal_id": role.terminal["id"], "id": held["id"]});
    window(core).await.req("agent.go_on", args).await
}

/// The sign-in in the folder is another one now, as far as its file shows.
fn signs_in_anew(pair: &Pair, text: &str) {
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
        wait("the letters to be taken", || {
            (queued(&core, &role) == 0).then_some(())
        })
        .await;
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

    signs_in_anew(&pair, "{ }");
    later(&core, 2 * MINUTE);
    let before = asked_who(&vendor);
    letter(&core, &pair, &role);
    is_told(&dialogue, 2).await;
    // The keychain of macOS does not show that somebody signed in.
    let seen = usize::from(ade_platform::host_os() != ade_platform::HostOs::Macos);
    let asked = asked_who(&vendor) - before;
    assert_eq!(asked, seen, "questions about the renewed sign-in");

    signs_in_anew(&pair, "{  }");
    later(&core, 2 * MINUTE);
    client_names(&vendor, &mut owner, &pair, "claude.ai").await;
    core.service().pty.reads_the_payer_again();
    letter(&core, &pair, &role);
    is_told(&dialogue, 3).await;

    *vendor.method.lock().unwrap() = Some("api_key");
    signs_in_anew(&pair, "{   }");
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
    *vendor.method.lock().unwrap() = Some("api_key");
    later(&core, 2 * MINUTE);
    core.service().pty.reads_the_payer_again();
    letter(&core, &pair, &role);
    is_told(&dialogue, 2).await;
    some_looks().await;
    some_looks().await;
    letter(&core, &pair, &role);
    some_looks().await;
    assert_eq!(dialogue.told(), 2, "a letter on a key that is known now");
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
    let answer = open.read().await;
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
            let answer = waiter.read().await;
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
