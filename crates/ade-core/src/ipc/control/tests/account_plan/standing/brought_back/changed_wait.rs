//! The same for an agent in a terminal that keeps `ade event wait` open: its end begins a turn, so
//! while another payer is there the wait hands nothing over (docs/contracts/accounts.md 1.7).
use super::{
    changed_payer::{By, asked_who, changed_row, later, some_looks},
    lifted::held,
    long_silence::row_that,
    *,
};
use crate::{pty::tests_hook, wire::control::ControlApprovalLetter};

/// An agent at rest on the plan, which hears its letters in its own wait.
pub(super) async fn at_rest(core: &Core, owner: &mut Client, pair: &Pair) -> Role {
    at_rest_as(core, owner, pair, "dev").await
}

pub(super) async fn at_rest_as(core: &Core, owner: &mut Client, pair: &Pair, key: &str) -> Role {
    let (started, launch) = core
        .launch(owner, &pair.project, &pair.first.id, key, "worker")
        .await;
    let terminal = started["terminal"].clone();
    let mut peer = verified_claude(core, &terminal, &launch, false).await;
    idle(core, &mut peer, &terminal, &launch).await;
    Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    }
}

/// The client is asked who is signed in, says this, and adehq knows it. Its answer about the limits
/// comes first where it is asked for them, and has to be one.
pub(super) async fn client_names(
    vendor: &Vendor,
    owner: &mut Client,
    pair: &Pair,
    method: &'static str,
) {
    vendor.says(2, now() + 300 * MINUTE);
    *vendor.method.lock().unwrap() = Some(method);
    let check = json!({"account_id": pair.first.id});
    let checked = owner.req("account.check_sign_in", check).await;
    let told = &ok(&checked)["account"]["sign_in"];
    assert_eq!(told["method"], method, "the scene: {checked}");
}

/// `ade event wait` for the mail, open in the core once this returns.
pub(super) async fn waits(core: &Core, role: &Role, wait_ms: u64) -> Client {
    let client = core.capability(&role.launch).await.0;
    waits_on(core, role, client, wait_ms).await
}

/// The same on this connection of the agent, which has asked for nothing yet.
pub(super) async fn waits_on(core: &Core, role: &Role, mut client: Client, wait_ms: u64) -> Client {
    let service = core.service();
    let tab = role.terminal["id"].as_str().unwrap();
    let generation = role.terminal["generation"].as_u64().unwrap();
    let before = service.mail.waits.calls(tab, generation);
    let args = json!({"for": [{"kind": "mail"}], "wait_ms": wait_ms});
    let request = json!({"t": "req", "id": 1, "op": "event.wait", "args": args});
    client.send(&request).await;
    if wait_ms > 1_000 {
        wait("the open wait", || {
            let open = service.mail.waits.calls(tab, generation);
            open.iter().any(|call| !before.contains(call)).then_some(())
        })
        .await;
    }
    client
}

/// The slice of a wait in which the command itself ends after `ends_in_ms`, as `ade` asks for it.
pub(super) async fn last_slice(core: &Core, role: &Role, wait_ms: u64, ends_in_ms: u64) -> Client {
    let features = [FEATURES, &["wait_end"]].concat();
    let auth = json!({"scheme": "role-capability", "proof": read_proof(&role.launch)});
    let (mut client, _) = core.hello(role.launch.pid, Some(auth), &features).await;
    let args = json!({"for": [{"kind": "mail"}], "wait_ms": wait_ms, "ends_in_ms": ends_in_ms});
    let request = json!({"t": "req", "id": 1, "op": "event.wait", "args": args});
    client.send(&request).await;
    client
}

pub(super) fn still_open(core: &Core, role: &Role) -> bool {
    let tab = role.terminal["id"].as_str().unwrap();
    let generation = role.terminal["generation"].as_u64().unwrap();
    let waits = &core.service().mail.waits;
    !waits.calls(tab, generation).is_empty()
}

/// What this connection gets next. A case that waits in vain says for what, so it is waited for a
/// little less than `Client::read` waits by itself.
pub(super) async fn in_time(client: &mut Client, what: &str) -> Value {
    let bound = BOUND - Duration::from_millis(200);
    let next = tokio::time::timeout(bound, client.read()).await;
    next.unwrap_or_else(|_| panic!("waited in vain for {what}"))
}

/// The letters for the agent that nobody has taken yet.
pub(super) fn queued(core: &Core, role: &Role) -> i64 {
    let queued = "SELECT count(*) FROM messages WHERE to_role_id = ?1 AND state = 'queued'";
    let row = (core.db()).query_row(queued, [role.id.as_str()], |row| row.get(0));
    row.unwrap()
}

/// The agent has got its letters. adehq notes that once the answer is written to the connection, so
/// the agent can have the answer a moment earlier (docs/contracts/tasks.md 3.2).
pub(super) async fn noted(core: &Core, role: &Role) {
    wait("the letter to be noted as given", || {
        (queued(core, role) == 0).then_some(())
    })
    .await;
}

/// Events: an agent stands with its wait open and gets a letter there. Then the settings name another
/// payer, or somebody signs in with a key or with a sign-in that may be billed by use. The next wait
/// keeps the next letter back and stays open. When the plan pays again, the same wait hands it over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_wait_hands_over_no_letter_after_the_change() {
    for by in [
        By::Settings(Names::Key),
        By::Settings(Names::Way),
        By::SignIn("api_key"),
        By::SignIn("oauth_token"),
    ] {
        let (core, vendor, mut owner, pair) = fixture().await;
        let role = at_rest(&core, &mut owner, &pair).await;
        println!("{by:?}");
        let mut first = waits(&core, &role, 20_000).await;
        letter(&core, &pair, &role);
        let answer = first.read().await;
        let met = ok(&answer);
        assert_eq!(met["state"], "met", "on the plan: {answer}");
        assert_eq!(met["messages"].as_array().unwrap().len(), 1);
        drop(first);

        let mut next = waits(&core, &role, 20_000).await;
        let file = match by {
            By::Settings(names) => Some(names.written(&core, &pair.first)),
            By::SignIn(method) => {
                *vendor.method.lock().unwrap() = Some(method);
                None
            }
        };
        later(&core, 2 * MINUTE);
        letter(&core, &pair, &role);
        some_looks().await;
        assert!(
            still_open(&core, &role),
            "the wait handed a letter over on {by:?}"
        );
        assert_eq!(
            queued(&core, &role),
            1,
            "{by:?}: the letter is nobody's yet"
        );
        let said = changed_row(&core, &role).await;
        assert_eq!(
            said["reason"], "payer_changed",
            "{by:?}: the row is silent: {said}"
        );
        assert!(said["paid_elsewhere"].is_object(), "{by:?}: why: {said}");
        let service = core.service();
        let store = service.store_handle().unwrap();
        let id = role.id.as_str().unwrap();
        let reader = (service.pty).letter_reader(&service, &store.lock().unwrap(), id);
        assert_eq!(
            reader,
            ControlApprovalLetter::Unwoken,
            "{by:?}: who reads a letter"
        );

        *vendor.method.lock().unwrap() = None;
        if let Some(file) = file {
            fs::remove_file(file).unwrap();
        } else {
            fs::write(pair.first.home.join(".credentials.json"), "{ }").unwrap();
        }
        later(&core, 2 * MINUTE);
        let answer = next.read().await;
        let met = ok(&answer);
        assert_eq!(met["state"], "met", "after the change: {answer}");
        assert_eq!(met["messages"].as_array().unwrap().len(), 1, "{answer}");
        assert_eq!(met["held"], Value::Null, "{answer}");
    }
}

/// Events: the time of a wait is over while the plan pays, while another payer is there with a letter
/// and without one, and while the client does not say who pays. Only the first end is an end: of the
/// others the answer says that it is held.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_that_runs_out_says_whether_its_end_is_held() {
    for (method, with_a_letter, held) in [
        (None, false, false),
        (Some("api_key"), true, true),
        (Some("api_key"), false, true),
        (Some("silent"), true, true),
        // A command that does not name its end brings no question by it, so nothing is known.
        (Some("silent"), false, false),
    ] {
        let (core, vendor, mut owner, pair) = fixture().await;
        let role = at_rest(&core, &mut owner, &pair).await;
        *vendor.method.lock().unwrap() = method;
        if method == Some("api_key") {
            client_names(&vendor, &mut owner, &pair, "api_key").await;
        }
        later(&core, 2 * MINUTE);
        if with_a_letter {
            letter(&core, &pair, &role);
        }
        let answer = waits(&core, &role, 700).await.read().await;
        println!("{method:?}, a letter {with_a_letter}: {answer}");
        let over = ok(&answer);
        assert_eq!(
            over["state"], "timeout",
            "something was handed over: {answer}"
        );
        assert_eq!(over["held"] == true, held, "the end is held: {answer}");
        assert_eq!(over["messages"], json!([]));
        assert_eq!(over["met"], json!([]));
        assert_eq!(queued(&core, &role), i64::from(with_a_letter));
    }
}

/// Event: a letter comes for an agent whose wait is open and whose last answer is old. The client is
/// asked once, and the wait hands the letter over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_wait_asks_the_client_once_for_a_letter() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = at_rest(&core, &mut owner, &pair).await;
    later(&core, 2 * MINUTE);
    let mut open = waits(&core, &role, 20_000).await;
    let before = asked_who(&vendor);
    some_looks().await;
    assert_eq!(asked_who(&vendor), before, "a question without a letter");
    letter(&core, &pair, &role);
    let answer = open.read().await;
    assert_eq!(ok(&answer)["state"], "met", "{answer}");
    assert_eq!(asked_who(&vendor) - before, 1, "questions");
}

/// Events: an agent looks once with `--timeout 0`. While a key is there it gets nothing and is told so.
/// The look asks no client, so while nothing is known the letter comes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_single_look_hands_nothing_over_and_asks_nobody() {
    for (method, held) in [("api_key", true), ("silent", false)] {
        let (core, vendor, mut owner, pair) = fixture().await;
        let role = at_rest(&core, &mut owner, &pair).await;
        *vendor.method.lock().unwrap() = Some(method);
        if held {
            client_names(&vendor, &mut owner, &pair, method).await;
        }
        later(&core, 2 * MINUTE);
        letter(&core, &pair, &role);
        let before = asked_who(&vendor);
        let answer = waits(&core, &role, 0).await.read().await;
        println!("{method}: {answer}");
        let seen = ok(&answer);
        let state = if held { "timeout" } else { "met" };
        assert_eq!(seen["state"], state, "the look: {answer}");
        assert_eq!(seen["held"] == true, held, "the look says it: {answer}");
        some_looks().await;
        assert_eq!(asked_who(&vendor), before, "{method}: questions by a look");
    }
}

/// Events: a key is there, and the agent waits only for the word that a message has come. While its
/// turn runs the word belongs to that turn and comes. Once the turn is over it would begin one, so it
/// is held like the rest.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_word_of_a_delivery_comes_only_while_the_turn_runs() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let mut role = at_rest(&core, &mut owner, &pair).await;
    letter(&core, &pair, &role);
    let (mut agent, _) = core.capability(&role.launch).await;
    let inbox = agent.req("mail.inbox", json!({})).await;
    let message = ok(&inbox)["messages"][0]["id"].clone();
    client_names(&vendor, &mut owner, &pair, "api_key").await;
    later(&core, 2 * MINUTE);
    let args = json!({"for": [{"kind": "delivered", "message_id": message}], "wait_ms": 700});

    let answer = agent.req("event.wait", args.clone()).await;
    let over = ok(&answer);
    assert_eq!(over["state"], "timeout", "after the turn: {answer}");
    assert_eq!(over["held"], true, "after the turn: {answer}");

    role.reports("UserPromptSubmit", json!({"prompt": "Send it"}))
        .await;
    let answer = agent.req("event.wait", args).await;
    let met = ok(&answer);
    assert_eq!(met["state"], "met", "while the turn runs: {answer}");
}

/// Events: the payer has changed and nobody knows it yet, or the client does not answer, and the wait
/// of an agent runs out by itself with nothing to bring. The client is asked once before that end, and
/// the wait goes on past it until the plan pays. Where the plan pays from the start it ends at the
/// answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_asks_once_who_pays_before_it_runs_out() {
    for method in [None, Some("api_key"), Some("oauth_token"), Some("silent")] {
        let (core, vendor, mut owner, pair) = fixture().await;
        let role = at_rest(&core, &mut owner, &pair).await;
        println!("{method:?}");
        *vendor.method.lock().unwrap() = method;
        later(&core, 2 * MINUTE);
        let before = asked_who(&vendor);
        let answer = last_slice(&core, &role, 700, 700).await.read().await;
        let over = ok(&answer);
        assert_eq!(over["state"], "timeout");
        assert_eq!(over["held"], true, "it ended before the answer: {answer}");

        let mut next = last_slice(&core, &role, 20_000, 0).await;
        if method.is_some() {
            wait("the question", || {
                (asked_who(&vendor) > before).then_some(())
            })
            .await;
            some_looks().await;
            assert!(still_open(&core, &role), "the wait ran out on {method:?}");
            assert_eq!(asked_who(&vendor) - before, 1, "{method:?}: questions");
            *vendor.method.lock().unwrap() = None;
            fs::write(pair.first.home.join(".credentials.json"), "{ }").unwrap();
            later(&core, 2 * MINUTE);
        }
        let answer = next.read().await;
        let over = ok(&answer);
        assert_eq!(over["state"], "timeout", "{answer}");
        assert_eq!(over["held"], Value::Null, "{answer}");
        let questions = 1 + usize::from(method.is_some());
        assert_eq!(asked_who(&vendor) - before, questions, "{method:?}: in all");
    }
}

/// Half an hour has passed since this agent met its limit, which has no date.
pub(super) fn limit_is_handed_off(core: &Core, role: &Role) {
    let service = core.service();
    let terminal = role.terminal["id"].as_str().unwrap();
    let generation = role.terminal["generation"].as_u64().unwrap();
    let limit = {
        let store = store(core);
        let store = store.lock().unwrap();
        store.undated_limit(terminal, generation).unwrap()
    };
    let (_, limit) = limit.expect("the scene: a limit without a date");
    (service.pty).test_look_at_undated_limits(&service, limit.since + 30 * MINUTE);
}

const PAYER_TOLD: &str = "notifications.owner_payer_changed";

/// Events: the settings name a key, and then a worker meets a limit without a date, which has a row of
/// its own after half an hour. Nothing works at the limit and nothing is paid, so from then on the limit
/// is the row, while the tab keeps the line of the payer. The limit ends, and the same change of the
/// payer is the row again. The person has one notice of each. An account whose client itself names a key
/// has no plan, and so no such limit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_is_the_row_before_another_payer_until_it_ends() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let mut role = at_rest(&core, &mut owner, &pair).await;
    let _open = waits(&core, &role, 60_000).await;
    let file = Names::Key.written(&core, &pair.first);
    later(&core, 2 * MINUTE);
    letter(&core, &pair, &role);
    let known = row_that(&core, &role, true).await;
    assert_eq!(known["reason"], "payer_changed", "the scene: {known}");
    Names::Key.is_named(&known["paid_elsewhere"], &file);
    wait("the notice of the payer", || {
        (traced(&core, PAYER_TOLD) > 0).then_some(())
    })
    .await;

    meets_its_limit(&core, &mut role).await;
    let row = row_that(&core, &role, true).await;
    assert_eq!(row["id"], known["id"], "before the limit has a row: {row}");
    limit_is_handed_off(&core, &role);
    let row = row_that(&core, &role, true).await;
    assert_eq!(row["reason"], "limit", "the limit is not the row: {row}");
    let line = held(&core, &role).await;
    assert_eq!(line["id"], known["id"], "the line of the payer in the tab");

    ends_a_turn_well(&core, &mut role).await;
    let row = row_that(&core, &role, true).await;
    assert_eq!(row["id"], known["id"], "the row after the limit: {row}");
    assert_eq!(queued(&core, &role), 1, "the letter was handed over");
    some_looks().await;
    some_looks().await;
    assert_eq!(traced(&core, PAYER_TOLD), 1, "notices of one change");
    let limit = traced(&core, "notifications.recovery_waiting_for_reset");
    assert_eq!(limit, 1, "notices of one limit");
}

/// Events: the same for a project's single agent. Nobody but the person hears of its limit, so the limit
/// is the row as soon as Claude says that it is idle, without the half hour. The limit ends, and the same
/// change of the payer is the row again. The person has one notice of each, and none for the account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_single_agents_limit_is_the_row_at_once_before_another_payer() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let mut role = at_rest(&core, &mut owner, &pair).await;
    let single = Change::SetAgentMode {
        project: &pair.project,
        mode: crate::wire::agents::AdapterAgentMode::Single,
    };
    store(&core).lock().unwrap().apply(&[single]).unwrap();
    let file = Names::Key.written(&core, &pair.first);
    later(&core, 2 * MINUTE);
    let known = row_that(&core, &role, true).await;
    assert_eq!(known["reason"], "payer_changed", "the scene: {known}");
    Names::Key.is_named(&known["paid_elsewhere"], &file);
    wait("the notice of the payer", || {
        (traced(&core, PAYER_TOLD) > 0).then_some(())
    })
    .await;

    meets_its_limit(&core, &mut role).await;
    let row = row_that(&core, &role, true).await;
    assert_eq!(row["id"], known["id"], "before the agent is idle: {row}");
    let idle = json!({"notification_type": "idle_prompt"});
    role.reports("Notification", idle).await;
    wait("the notice of the limit", || {
        (traced(&core, "notifications.owner_limit") > 0).then_some(())
    })
    .await;
    let row = row_that(&core, &role, true).await;
    assert_eq!(row["reason"], "limit", "the limit is not the row: {row}");
    let line = held(&core, &role).await;
    assert_eq!(line["id"], known["id"], "the line of the payer in the tab");

    ends_a_turn_well(&core, &mut role).await;
    let row = row_that(&core, &role, true).await;
    assert_eq!(row["id"], known["id"], "the row after the limit: {row}");
    some_looks().await;
    some_looks().await;
    assert_eq!(traced(&core, PAYER_TOLD), 1, "notices of one change");
    let limit = traced(&core, "notifications.owner_limit");
    assert_eq!(limit, 1, "notices of one limit");
    let account = traced(&core, "notifications.recovery_waiting_for_reset");
    assert_eq!(account, 0, "notices for the account");
}

/// An agent that has begun no turn, with nothing written to it and nothing in its conversation, and
/// without the wait that it should keep open: the one that adehq takes up again by itself for a letter
/// (tasks.md 3.3).
async fn untouched(core: &Core, owner: &mut Client, pair: &Pair) -> Role {
    let (started, launch) = core
        .launch(owner, &pair.project, &pair.first.id, "pm", "pm")
        .await;
    assert_eq!(first_message(&launch), None, "the scene: a first message");
    // The scene puts an exchange into a conversation that has no file yet.
    let home = PathBuf::from(launch.env.get(OsStr::new("CLAUDE_CONFIG_DIR")).unwrap());
    let conversation = format!("{}.jsonl", launch.session);
    let file = home.join("projects/team-fixture").join(conversation);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, "").unwrap();
    let terminal = started["terminal"].clone();
    let mut peer = verified_claude(core, &terminal, &launch, false).await;
    idle(core, &mut peer, &terminal, &launch).await;
    let now = adapter(core, &terminal).unwrap();
    assert!(now["last_prompt_submit"].is_null(), "the scene: {now}");
    assert!(now["turn"]["end"].is_null(), "the scene: {now}");
    Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    }
}

/// Lets whoever waits at the step go on, also where the case ends before it meant to.
pub(super) struct Parked(pub(super) Arc<tests_hook::Gate>);

impl Drop for Parked {
    fn drop(&mut self) {
        self.0.open();
    }
}

/// Events: another payer is known for an agent that has begun no turn and stands without its wait, and
/// then a letter comes. adehq looks whether to take the agent up again for it, and does not: the
/// session that runs stays the one it was, no other begins, and the tab has the one line of the payer.
/// It is the look at the payer before the session is stopped that keeps it so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_payer_keeps_an_untouched_agent_from_being_taken_up_for_a_letter() {
    let (core, vendor, mut owner, pair) = fixture().await;
    let role = untouched(&core, &mut owner, &pair).await;
    client_names(&vendor, &mut owner, &pair, "api_key").await;
    later(&core, 2 * MINUTE);
    // The look of this row is two minutes on, so from here the agent also stands without its wait.
    let known = row_that(&core, &role, true).await;
    assert_eq!(known["reason"], "payer_changed", "the scene: {known}");
    assert_eq!(known["paid_elsewhere"]["kind"], "key", "the scene: {known}");

    let terminal = role.terminal["id"].as_str().unwrap();
    let generation = role.terminal["generation"].as_u64().unwrap();
    let looked = Parked(tests_hook::park_at(
        "late mailbox attempt finished",
        terminal,
    ));
    letter(&core, &pair, &role);
    let row = row_that(&core, &role, true).await;
    assert_eq!(row["id"], known["id"], "the row with a letter: {row}");
    // Without this the case would pass where adehq never thought of taking the agent up.
    let end = tokio::time::timeout(BOUND, looked.0.arrived()).await;
    end.expect("adehq did not look whether to take the agent up for the letter");

    assert_no_launch(&core);
    let runs = terminal_generation(&core, &role.terminal, generation);
    assert!(runs.is_some(), "the session does not run any more");
    let session = adapter(&core, &role.terminal).unwrap()["binding"]["session"]["id"].clone();
    assert_eq!(session, role.launch.session.as_str(), "the session");
    let next = {
        let store = store(&core);
        let store = store.lock().unwrap();
        store.generation(terminal, generation + 1).unwrap()
    };
    assert!(next.is_none(), "another session was prepared");
    assert_eq!(role.launch.input_bytes.load(Ordering::Acquire), 0);
    assert_eq!(queued(&core, &role), 1, "the letter");

    // The window of this build knows every line that could stand there.
    let lines = ["unread_wait", "payer_changed_wait", "letters_held"];
    let features = [FEATURES, &lines, &["read_waiting_mail"]].concat();
    let (mut window, _) = core.hello(core.owner_pid, None, &features).await;
    let list = window.req("terminal.list", json!({})).await;
    let tabs = ok(&list)["terminals"].as_array().unwrap();
    let tab = tabs.iter().find(|tab| tab["id"] == role.terminal["id"]);
    let tab = tab.unwrap();
    assert_eq!(tab["state"], "running", "{tab}");
    assert_eq!(tab["waits"]["id"], known["id"], "{tab}");
    assert_eq!(tab["letters_held"]["id"], known["id"], "{tab}");
    assert!(tab.get("mail_work_after").is_none(), "{tab}");
    assert!(tab.get("mail_resume_refusal").is_none(), "{tab}");
    assert_ne!(tab["read_waiting_mail"], true, "{tab}");
}
