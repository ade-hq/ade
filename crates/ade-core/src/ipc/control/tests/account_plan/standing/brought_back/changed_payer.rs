//! An agent whose payer changes while it works: the letters wait there, whoever put it to work
//! (docs/contracts/accounts.md 1.7).
use super::{
    changed_wait::{client_names, queued},
    *,
};

/// The person starts the agent in the dialogue on the first account, which they name.
pub(super) async fn starts(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    dialogue: &Dialogue,
) -> Role {
    let args = json!({
        "project_id": pair.project, "client": "claude_code", "managed": true,
        "role": {"key": "dev", "title": "dev"}, "cwd": {"kind": "project"},
        "control": {"set": "worker"}, "account_id": pair.first.id,
    });
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let launch = dialogue.launch();
    let terminal = ok(&response)["terminal"].clone();
    let peer = verified_claude(core, &terminal, &launch, false).await;
    Role {
        id: ok(&response)["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    }
}

/// How often the client was asked who is signed in.
pub(super) fn asked_who(vendor: &Vendor) -> usize {
    vendor.status_after.lock().unwrap().len()
}

/// Each answer of the client is this much older by now, and the settings are read again.
pub(super) fn later(core: &Core, by: i64) {
    let service = core.service();
    service.accounts.proofs.age_plans(by);
    service.pty.age_questions(by);
    service.pty.reads_the_payer_again();
}

/// The row in the window of this build, after the core's look at the tab in two minutes.
pub(super) async fn changed_row(core: &Core, role: &Role) -> Value {
    row(core, role).await;
    shown_row(core, role).await
}

/// The same as it stands now, also of a tab whose session is over.
pub(super) async fn shown_row(core: &Core, role: &Role) -> Value {
    let features = [FEATURES, &["unread_wait", "payer_changed_wait"]].concat();
    let (mut window, _) = core.hello(core.owner_pid, None, &features).await;
    let list = window.req("terminal.list", json!({})).await;
    let tabs = ok(&list)["terminals"].as_array().unwrap();
    let tab = tabs.iter().find(|tab| tab["id"] == role.terminal["id"]);
    tab.unwrap()["waits"].clone()
}

/// The agent reads its mail, as it does in the turn that the notice of a letter begins. This one does
/// nothing by itself.
pub(super) async fn reads(core: &Core, role: &Role) {
    let (mut agent, _) = core.capability(&role.launch).await;
    ok(&agent.req("mail.inbox", json!({})).await);
    wait("the letters to be taken", || {
        (queued(core, role) == 0).then_some(())
    })
    .await;
}

/// The core looks at the dialogue several times a second, and asks as often.
pub(super) async fn some_looks() {
    tokio::time::sleep(Duration::from_secs(1)).await;
}

async fn person_writes(owner: &mut Client, role: &Role, text: &str) {
    // The core takes only a random id here.
    let id = "8d3f2f1e-4c5b-4a6d-9e7f-0a1b2c3d4e01";
    let message = json!({"kind": "submit", "id": id, "text": text});
    let args = json!({"terminal_id": role.terminal["id"],
        "expect_generation": role.terminal["generation"], "action": message});
    ok(&owner.req("dialogue.turn", args).await);
}

#[derive(Clone, Copy, Debug)]
pub(super) enum By {
    /// The person writes it into the settings.
    Settings(Names),
    /// The person signs in outside adehq, and only the client can say with what.
    SignIn(&'static str),
}

/// Events: an agent works on the plan and gets its letters. Then the settings name another payer, or
/// somebody signs in with a key or with a sign-in that may be billed by use. The next letter begins no
/// turn and the row says why. A message of the person goes out at once and lifts nothing. When the
/// plan pays again, the letter goes out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_letter_begins_a_turn_once_the_payer_has_changed_during_the_work() {
    let settings = Names::KINDS.map(By::Settings);
    let sign_ins = [By::SignIn("api_key"), By::SignIn("oauth_token")];
    for by in settings.into_iter().chain(sign_ins) {
        let (core, vendor, mut owner, pair) = fixture().await;
        let Some(dialogue) = Dialogue::install(&core).await else {
            return;
        };
        let role = starts(&core, &mut owner, &pair, &dialogue).await;
        letter(&core, &pair, &role);
        is_told(&dialogue, 1).await;
        println!("{by:?}");

        let mut file = None;
        match by {
            By::Settings(names) => file = Some(names.written(&core, &pair.first)),
            By::SignIn(method) => *vendor.method.lock().unwrap() = Some(method),
        }
        later(&core, 2 * MINUTE);
        letter(&core, &pair, &role);
        some_looks().await;
        assert_eq!(dialogue.told(), 1, "a letter began a turn on {by:?}");
        let wait_now = changed_row(&core, &role).await;
        assert_eq!(wait_now["reason"], "payer_changed", "{by:?}: {wait_now}");
        match by {
            By::Settings(names) => {
                let file = file.as_ref().unwrap();
                names.is_named(&wait_now["paid_elsewhere"], file);
                assert_value_stays_in(file, &core, &[&wait_now]);
            }
            By::SignIn(method) => {
                let kind = if method == "api_key" { "key" } else { "way" };
                assert_eq!(wait_now["paid_elsewhere"], json!({"kind": kind}), "{by:?}");
            }
        }

        person_writes(&mut owner, &role, "Go on").await;
        is_told(&dialogue, 2).await;
        assert_eq!(said(&dialogue, 1), "Go on");
        core.service().pty.reads_the_payer_again();
        some_looks().await;
        assert_eq!(dialogue.told(), 2, "a plain message let a letter through");

        *vendor.method.lock().unwrap() = None;
        if let Some(file) = file {
            fs::remove_file(file).unwrap();
        } else {
            // Only the file in the folder shows it.
            fs::write(pair.first.home.join(".credentials.json"), "{ }").unwrap();
        }
        later(&core, 2 * MINUTE);
        is_told(&dialogue, 3).await;
    }
}

/// Events: the settings name a key during the work, before any letter. Two letters come and the client
/// is asked twice. The plan pays again, and then a key once more. The person has one entry and one
/// notice for each change, and none in between.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_during_the_work_tells_the_person_once() {
    const NOTICE: &str = "notifications.owner_payer_changed";
    let (core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let role = starts(&core, &mut owner, &pair, &dialogue).await;
    assert_eq!(changed_row(&core, &role).await, Value::Null, "on the plan");

    let file = Names::Key.written(&core, &pair.first);
    core.service().pty.reads_the_payer_again();
    wait("the notice without a letter", || {
        (traced(&core, NOTICE) > 0).then_some(())
    })
    .await;
    let first = changed_row(&core, &role).await;
    assert_eq!(first["reason"], "payer_changed", "{first}");
    Names::Key.is_named(&first["paid_elsewhere"], &file);
    assert_eq!(row(&core, &role).await, Value::Null, "an older window");
    for _ in 0..2 {
        letter(&core, &pair, &role);
        later(&core, 2 * MINUTE);
        some_looks().await;
        some_looks().await;
    }
    assert_eq!(traced(&core, NOTICE), 1, "notifications for one change");
    assert_eq!(changed_row(&core, &role).await, first, "one entry");

    fs::remove_file(file).unwrap();
    later(&core, 2 * MINUTE);
    is_told(&dialogue, 2).await;
    reads(&core, &role).await;
    assert_eq!(
        changed_row(&core, &role).await,
        Value::Null,
        "the entry stays"
    );

    Names::Key.written(&core, &pair.first);
    core.service().pty.reads_the_payer_again();
    wait("the notice of the next change", || {
        (traced(&core, NOTICE) > 1).then_some(())
    })
    .await;
    let next = changed_row(&core, &role).await;
    assert_eq!(next["reason"], "payer_changed", "{next}");
    assert_ne!(next["id"], first["id"], "each change has its own entry");
    assert_eq!(traced(&core, NOTICE), 2, "notifications for two changes");
}

/// Event: a person starts an agent where the settings already name another payer. That is their word:
/// the letters come, and the client is not asked. The client may name that key too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_was_started_on_another_payer_gets_its_letters() {
    for names in Names::KINDS {
        let (core, vendor, mut owner, pair) = fixture().await;
        let Some(dialogue) = Dialogue::install(&core).await else {
            return;
        };
        names.written(&core, &pair.first);
        let role = starts(&core, &mut owner, &pair, &dialogue).await;
        let before = asked_who(&vendor);
        letter(&core, &pair, &role);
        println!("{names:?}");
        is_told(&dialogue, 1).await;
        assert_eq!(asked_who(&vendor), before, "{names:?}: questions");

        if names != Names::Key {
            continue;
        }
        *vendor.method.lock().unwrap() = Some("api_key");
        let check = json!({"account_id": pair.first.id});
        let checked = owner.req("account.check_sign_in", check).await;
        assert_eq!(ok(&checked)["account"]["sign_in"]["method"], "api_key");
        core.service().pty.reads_the_payer_again();
        letter(&core, &pair, &role);
        is_told(&dialogue, 2).await;
    }
}

/// Event: the agent was started on one other payer, and by now the settings name a different one. The
/// person's word was for the first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_payer_than_the_one_from_the_start_keeps_the_letters() {
    for (first, then) in [
        (Names::Key, Names::Way),
        (Names::Key, Names::KeyCommand),
        (Names::Way, Names::Key),
        (Names::Address, Names::Key),
    ] {
        let (core, _vendor, mut owner, pair) = fixture().await;
        let Some(dialogue) = Dialogue::install(&core).await else {
            return;
        };
        first.written(&core, &pair.first);
        let role = starts(&core, &mut owner, &pair, &dialogue).await;
        letter(&core, &pair, &role);
        is_told(&dialogue, 1).await;

        let file = then.written(&core, &pair.first);
        core.service().pty.reads_the_payer_again();
        letter(&core, &pair, &role);
        some_looks().await;
        println!("{first:?}, then {then:?}");
        assert_eq!(dialogue.told(), 1, "a letter on {then:?} after {first:?}");
        let wait_now = changed_row(&core, &role).await;
        then.is_named(&wait_now["paid_elsewhere"], &file);
    }
}

/// Events: the agent was started on a key. Then the plan pays, or another payer comes, and the core sees
/// it. The person's word at the start is over with that, so the same key holds the letter when it comes
/// back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_payer_of_the_start_is_another_one_once_it_was_gone() {
    for between in [None, Some(Names::Way)] {
        let (core, _vendor, mut owner, pair) = fixture().await;
        let Some(dialogue) = Dialogue::install(&core).await else {
            return;
        };
        let file = Names::Key.written(&core, &pair.first);
        let role = starts(&core, &mut owner, &pair, &dialogue).await;
        letter(&core, &pair, &role);
        is_told(&dialogue, 1).await;
        println!("in between {between:?}");
        match between {
            Some(names) => {
                names.written(&core, &pair.first);
            }
            None => fs::remove_file(&file).unwrap(),
        }
        later(&core, 2 * MINUTE);
        some_looks().await;
        some_looks().await;
        let seen = changed_row(&core, &role).await;
        // The agent has not read the first letter, and on the plan the row says only that.
        let changed = seen["reason"] == "payer_changed";
        assert_eq!(changed, between.is_some(), "in between: {seen}");

        Names::Key.written(&core, &pair.first);
        later(&core, 2 * MINUTE);
        letter(&core, &pair, &role);
        some_looks().await;
        some_looks().await;
        assert_eq!(dialogue.told(), 1, "the key of the start came back");
        let row = changed_row(&core, &role).await;
        Names::Key.is_named(&row["paid_elsewhere"], &file);
    }
}

/// Events: the agent was started where the settings name an address. Then the client names a key beside
/// it, and the core sees that. The key goes again and the address is still there: the person's word at
/// the start is over, so the next letter waits for them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_word_of_the_start_is_over_once_another_payer_came_beside_it() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let file = Names::Address.written(&core, &pair.first);
    let role = starts(&core, &mut owner, &pair, &dialogue).await;
    letter(&core, &pair, &role);
    is_told(&dialogue, 1).await;

    client_names(&vendor, &mut owner, &pair, "api_key").await;
    later(&core, 2 * MINUTE);
    some_looks().await;
    let beside = changed_row(&core, &role).await;
    assert_eq!(beside["paid_elsewhere"]["kind"], "key", "beside: {beside}");

    client_names(&vendor, &mut owner, &pair, "claude.ai").await;
    later(&core, 2 * MINUTE);
    letter(&core, &pair, &role);
    some_looks().await;
    some_looks().await;
    assert_eq!(dialogue.told(), 1, "the word of the start came back");
    let row = changed_row(&core, &role).await;
    Names::Address.is_named(&row["paid_elsewhere"], &file);
}

/// Event: the agent was started on a key, and the clock of the computer is set back. What the core read
/// before that is no news from the future: another payer is seen as soon as ever.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clock_that_was_set_back_keeps_no_old_payer() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    Names::Key.written(&core, &pair.first);
    let role = starts(&core, &mut owner, &pair, &dialogue).await;
    letter(&core, &pair, &role);
    is_told(&dialogue, 1).await;
    Names::Way.written(&core, &pair.first);
    core.service().pty.sets_the_clock_back(60 * MINUTE);
    letter(&core, &pair, &role);
    some_looks().await;
    assert_eq!(dialogue.told(), 1, "a letter on what was read before");
}

/// Event: the client says nothing when it is asked. That is no change of the payer: the letter waits
/// and nobody is named. A minute later the client is asked again and names the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_client_keeps_the_letter_until_it_names_the_plan() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let role = starts(&core, &mut owner, &pair, &dialogue).await;
    *vendor.method.lock().unwrap() = Some("silent");
    later(&core, 2 * MINUTE);
    let before = asked_who(&vendor);
    letter(&core, &pair, &role);
    wait("the question", || {
        (asked_who(&vendor) > before).then_some(())
    })
    .await;
    some_looks().await;
    assert_eq!(dialogue.told(), 0, "a letter began a turn on silence");
    let asked = asked_who(&vendor);
    some_looks().await;
    assert_eq!(asked_who(&vendor), asked, "not before the minute is over");
    let wait_now = changed_row(&core, &role).await;
    assert_eq!(wait_now, Value::Null, "a row while the client is silent");

    *vendor.method.lock().unwrap() = None;
    later(&core, 2 * MINUTE);
    is_told(&dialogue, 1).await;
}

/// Events: letters come one after another. One answer of the client serves those of its minute, and
/// the next minute it is asked once more. Without a letter nobody asks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_answer_serves_the_letters_of_its_minute() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let role = starts(&core, &mut owner, &pair, &dialogue).await;
    later(&core, 2 * MINUTE);
    let before = asked_who(&vendor);
    some_looks().await;
    assert_eq!(asked_who(&vendor), before, "a question without a letter");
    for told in 1..=3 {
        letter(&core, &pair, &role);
        is_told(&dialogue, told).await;
        assert_eq!(asked_who(&vendor) - before, 1, "questions, letter {told}");
    }
    later(&core, 2 * MINUTE);
    letter(&core, &pair, &role);
    is_told(&dialogue, 4).await;
    assert_eq!(
        asked_who(&vendor) - before,
        2,
        "questions in the next minute"
    );
}

/// Event: the client has just named the plan for one letter, and somebody signs in with a key outside
/// adehq. Within the same minute the next letter comes. That answer was for the sign-in before, so the
/// letter waits, and the next question names the key.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_counts_only_for_the_sign_in_that_it_was_given_for() {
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
    later(&core, 2 * MINUTE);
    letter(&core, &pair, &role);
    is_told(&dialogue, 1).await;

    let file = pair.first.home.join(".claude.json");
    let text = fs::read_to_string(&file).unwrap_or_else(|_| "{}".into());
    let mut state: Value = serde_json::from_str(&text).unwrap();
    state["primaryApiKey"] = json!("fixture");
    fs::write(file, state.to_string()).unwrap();
    *vendor.method.lock().unwrap() = Some("api_key");
    letter(&core, &pair, &role);
    some_looks().await;
    assert_eq!(
        dialogue.told(),
        1,
        "a letter on an answer for another sign-in"
    );

    later(&core, 2 * MINUTE);
    some_looks().await;
    assert_eq!(dialogue.told(), 1, "a letter on a key");
    let wait_now = changed_row(&core, &role).await;
    assert_eq!(
        wait_now["paid_elsewhere"],
        json!({"kind": "key"}),
        "{wait_now}"
    );
}
