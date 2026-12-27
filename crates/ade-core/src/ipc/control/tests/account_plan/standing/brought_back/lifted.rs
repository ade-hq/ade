//! The person lets an agent go on whose payer changed during its work (docs/contracts/accounts.md
//! 1.7): what the tab offers, what comes then, and when that word is over.
use super::{
    changed_payer::{By, asked_who, changed_row, later, some_looks, starts},
    changed_wait::{at_rest, client_names, queued, still_open, waits},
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
    let answer = open.read().await;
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

/// The letter in the list that its sender reads.
async fn listed(sender: &mut Client, pair: &Pair, letter: &Value) -> Value {
    let list = (sender.req("mail.list", json!({"project_id": pair.project}))).await;
    let letters = ok(&list)["messages"].as_array().unwrap();
    let found = letters.iter().find(|one| one["id"] == *letter);
    found.unwrap()["delivery"].clone()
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
        let task = json!({"project_id": pair.project, "title": "A page", "kind": "routine"});
        let created = owner.mutation("task.create", task, Uuid::now_v7()).await;
        let task = ok(&created)["task"]["id"].clone();
        let given = json!({"task_id": task, "purpose": "lead",
            "to": {"kind": "role", "role_id": lead["role"]["id"]}});
        ok(&owner.mutation("task.dispatch", given, Uuid::now_v7()).await);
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
        let first = match by {
            By::Settings(_) => why,
            By::SignIn(_) => "asking",
        };
        assert_eq!(message["delivery"]["kept"], first, "why the letter waits");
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
        wait("the letters to be taken", || {
            (queued(&core, &role) == 0).then_some(())
        })
        .await;
        let taken = listed(&mut lead, &pair, &message["id"]).await;
        assert_ne!(taken["state"], "queued", "{taken}");
        assert_eq!(taken["kept"], Value::Null, "after the press: {taken}");
    }
}

/// The agent's turn is over, and its letter is taken.
async fn rests(core: &Core, role: &Role) {
    let service = core.service();
    let terminal = role.terminal["id"].as_str().unwrap();
    let generation = role.terminal["generation"].as_u64().unwrap();
    wait("the end of the turn", || {
        let store = store(core);
        let store = store.lock().unwrap();
        let runs = service.pty.turn_runs(&store, (terminal, generation));
        drop(store);
        (!runs && queued(core, role) == 0).then_some(())
    })
    .await;
}

/// Event: a letter is written to an agent at rest whose client has not said for a while who pays. The
/// sender hears at once that adehq is asking. Then the letter goes, or the reason takes that place,
/// and whoever watches the letters is told so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_answer_says_that_adehq_is_asking_who_pays() {
    for (method, then) in [
        ("claude.ai", None),
        ("api_key", Some("key")),
        ("silent", Some("unknown")),
    ] {
        let (core, vendor, mut owner, pair) = fixture().await;
        let Some(dialogue) = Dialogue::install(&core).await else {
            return;
        };
        let role = starts(&core, &mut owner, &pair, &dialogue).await;
        letter(&core, &pair, &role);
        is_told(&dialogue, 1).await;
        rests(&core, &role).await;
        println!("{method}");
        *vendor.method.lock().unwrap() = Some(method);
        later(&core, 2 * MINUTE);
        let mut watcher = window(&core).await;
        let topics = json!({"topics": ["tasks"]});
        ok(&watcher.req("events.subscribe", topics).await);

        let letter = json!({"project_id": pair.project, "text": "Read the page",
            "to": {"kind": "role", "role_id": role.id}});
        let sent = (owner.mutation("mail.send", letter, Uuid::now_v7())).await;
        let message = ok(&sent)["message"].clone();
        assert_eq!(message["delivery"]["kept"], "asking", "the first answer");
        let mut said = Vec::new();
        loop {
            let event = watcher.read().await;
            let told = &event["data"]["message"];
            if event["name"] != "mail.updated" || told["id"] != message["id"] {
                continue;
            }
            let (state, kept) = (&told["delivery"]["state"], &told["delivery"]["kept"]);
            said.push(format!("{state} {kept}"));
            println!("{event}");
            match then {
                None if state != "queued" => break,
                Some(why) if kept == why => break,
                _ => assert_eq!(kept, "asking", "before the answer: {said:?}"),
            }
        }
        assert_eq!(dialogue.told(), if then.is_none() { 2 } else { 1 });
        let now = listed(&mut owner, &pair, &message["id"]).await;
        assert_eq!(now["kept"], then.map_or(Value::Null, Value::from), "{now}");
    }
}
