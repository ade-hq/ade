//! A person's press on an agent that adehq holds back after an opening is consent only to the words that
//! stood before it (docs/contracts/core-ipc.md 4.10).
use super::*;

/// The press started nobody and says why.
#[track_caller]
fn is_told(answer: &Value, reason: &str) {
    assert_eq!(answer["error"]["code"], "conflict", "{answer}");
    let details = &answer["error"]["details"];
    assert_eq!(details["reason"], reason, "{answer}");
}

fn signs_in_with(case: &Case, method: &'static str) {
    let named = match case.own.client {
        AccountClient::ClaudeCode => CLAUDE_SIGNED_IN_WITH,
        _ => SIGNED_IN_WITH,
    };
    fs::write(case.own.home.join(named), method).unwrap();
    *case.answer.lock().unwrap() = Some(method);
}

/// adehq is opened again while the client of the account hangs at the question.
async fn hangs_at_the_opening(case: &mut Case) -> usize {
    let before = questions(&case.own);
    fs::write(case.own.home.join(HANGS), "").unwrap();
    case.core.restart();
    wait("the question to the client that hangs", || {
        (questions(&case.own) > before).then_some(())
    })
    .await;
    questions(&case.own)
}

fn answers(case: &Case) {
    fs::remove_file(case.own.home.join(HANGS)).unwrap();
}

async fn rows(owner: &mut Client, which: &str) -> Vec<Value> {
    let status = owner.req("core.status", json!({})).await;
    let rows = ok(&status)[which].as_array();
    rows.cloned().unwrap_or_default()
}

/// Event: the row says that the client did not answer, and the client is asked just then and hangs. The
/// press starts the agent all the same and asks nobody.
async fn starts_at_once_on_a_silent_row(client: AccountClient) {
    let mut case = Case::of_a_window(client).await;
    let agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    let asked = hangs_at_the_opening(&mut case).await;
    let mut owner = case.core.owner().await;
    agent.is_silent(&case, &mut owner).await;
    case.nobody_launched();
    let press = agent.is_pressed(&case, &case.own, Some("silent")).await;
    case.come_back(&[&agent]).await;
    ok(&press.await.unwrap());
    assert_eq!(questions(&case.own), asked, "{client:?}: nobody is asked");
    agent.waits_no_more(&mut owner).await;
    answers(&case);
    tokio::time::sleep(Duration::from_secs(2)).await;
    case.nobody_launched();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_on_a_silent_row_starts_at_once_and_asks_nobody_claude() {
    starts_at_once_on_a_silent_row(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_on_a_silent_row_starts_at_once_and_asks_nobody_codex() {
    starts_at_once_on_a_silent_row(AccountClient::Codex).await;
}

/// Event: the person presses while adehq still checks who pays. The press waits for the question that is
/// under way and puts none of its own. The plan starts the agent once. A key starts nobody: the press
/// and the row say so, and the next press, made with that word read, starts it.
async fn waits_for_the_answer(client: AccountClient) {
    let (by_plan, keys) = methods(client);
    for method in [by_plan, keys[0]] {
        let mut case = Case::of_a_window(client).await;
        let agent = Resting::new(&case, "worker", &case.own).await;
        let _window = case.closes().await;
        case.since_the_reading(&case.own, Now::Plan);
        signs_in_with(&case, method);
        let asked = hangs_at_the_opening(&mut case).await;
        let mut owner = case.core.owner().await;
        assert_eq!(agent.shown(&mut owner).await.as_deref(), Some(WAITS[0]));
        let press = agent.is_pressed(&case, &case.own, Some("checking")).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!press.is_finished(), "{client:?}: the press waits");
        case.nobody_launched();
        answers(&case);
        if method == by_plan {
            case.come_back(&[&agent]).await;
            ok(&press.await.unwrap());
        } else {
            is_told(&press.await.unwrap(), "key_pays");
            let row = agent.row(&mut owner).await.expect("its row");
            assert_eq!(row["reason"], "key", "{row}");
            case.nobody_launched();
            let press = agent.is_pressed(&case, &case.own, Some("key")).await;
            case.come_back(&[&agent]).await;
            ok(&press.await.unwrap());
        }
        assert_eq!(questions(&case.own), asked, "{client:?}, {method}");
        agent.waits_no_more(&mut owner).await;
        tokio::time::sleep(Duration::from_secs(2)).await;
        case.nobody_launched();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_while_adehq_checks_waits_for_the_answer_claude() {
    waits_for_the_answer(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_while_adehq_checks_waits_for_the_answer_codex() {
    waits_for_the_answer(AccountClient::Codex).await;
}

/// Event: the client says nothing to a press that was made while adehq checked. Nobody starts by that.
/// The rows of both agents of the account say it, and the next press starts its own agent alone.
async fn is_told_of_the_silence(client: AccountClient) {
    let mut case = Case::of_a_window(client).await;
    let pressed = Resting::new(&case, "pressed", &case.own).await;
    let other = Resting::new(&case, "other", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Silent);
    case.core.restart();
    let mut owner = case.core.owner().await;
    let press = pressed.is_pressed(&case, &case.own, Some("checking")).await;
    is_told(&press.await.unwrap(), "payer_unanswered");
    for agent in [&pressed, &other] {
        let row = agent.shown(&mut owner).await;
        assert_eq!(row.as_deref(), Some(WAITS[1]), "{client:?}");
    }
    case.nobody_launched();
    let press = pressed.is_pressed(&case, &case.own, Some("silent")).await;
    case.come_back(&[&pressed]).await;
    ok(&press.await.unwrap());
    pressed.waits_no_more(&mut owner).await;
    assert_eq!(other.shown(&mut owner).await.as_deref(), Some(WAITS[1]));
    case.nobody_launched();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_that_the_client_does_not_answer_starts_nobody_claude() {
    is_told_of_the_silence(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_that_the_client_does_not_answer_starts_nobody_codex() {
    is_told_of_the_silence(AccountClient::Codex).await;
}

/// Event: the client names a key after the person has read another word, or before they have read any.
/// Each such press is told of the key and starts nobody. The one that has read of it starts the agent.
async fn is_told_of_a_key_named_since(client: AccountClient) {
    let mut case = Case::of_a_window(client).await;
    let agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Silent);
    case.core.restart();
    let mut owner = case.core.owner().await;
    agent.is_silent(&case, &mut owner).await;
    signs_in_with(&case, methods(client).1[0]);
    case.core.service().age_reopened(10 * MINUTE);
    assert_eq!(agent.line(&case.core).await, "unavailable", "{client:?}");
    for seen in [Some("silent"), Some("checking"), Some("unknown"), None] {
        let press = agent.is_pressed(&case, &case.own, seen).await;
        is_told(&press.await.unwrap(), "key_pays");
        let row = agent.row(&mut owner).await.expect("its row");
        assert_eq!(row["reason"], "key", "the row says why: {row}");
        case.nobody_launched();
    }
    // The tab says so also after the summary is dismissed.
    dismissed(&mut owner).await;
    assert!(rows(&mut owner, "restore_summary").await.is_empty());
    let held = rows(&mut owner, "held_agents").await;
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!(held[0]["reason"], "key", "{held:?}");
    let press = agent.is_pressed(&case, &case.own, Some("key")).await;
    case.come_back(&[&agent]).await;
    ok(&press.await.unwrap());
    assert!(rows(&mut owner, "held_agents").await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_that_has_not_read_of_the_key_starts_nobody_claude() {
    is_told_of_a_key_named_since(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_that_has_not_read_of_the_key_starts_nobody_codex() {
    is_told_of_a_key_named_since(AccountClient::Codex).await;
}

/// A setting gives another address for the work. The file that has it.
fn sends_the_work_to(case: &Case, address: &str) -> PathBuf {
    if case.own.client == AccountClient::Codex {
        let file = case.own.home.join("config.toml");
        let before = fs::read_to_string(&file).unwrap_or_default();
        fs::write(&file, format!("openai_base_url = \"{address}\"\n{before}")).unwrap();
        return file;
    }
    let folder = case.core.root.path().join("team/.claude");
    fs::create_dir_all(&folder).unwrap();
    let settings = json!({"env": {"ANTHROPIC_BASE_URL": address}});
    fs::write(folder.join("settings.json"), settings.to_string()).unwrap();
    folder.join("settings.json")
}

/// Event: a setting sends the work to another address, so nobody can say who pays. The row names the file
/// and no value from it. A press that has not read so starts nobody, and the one that has, or that has
/// read of a key, which is worse, starts the agent.
async fn is_told_that_the_payer_is_hidden(client: AccountClient, read: &str) {
    let mut case = Case::of_a_window(client).await;
    let agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    // Put together here, so that no other text of the case has it.
    let value = ["https://fixture", "value.invalid"].join("-");
    let file = sends_the_work_to(&case, &value);
    let asked = questions(&case.own);
    case.core.restart();
    let mut owner = case.core.owner().await;
    assert_eq!(agent.line(&case.core).await, "payer_hidden", "{client:?}");
    let row = agent.row(&mut owner).await.unwrap();
    println!("{client:?}, a hidden payer: {row}");
    let named = Path::new(row["paid_elsewhere"]["path"].as_str().unwrap());
    assert_eq!(
        fs::canonicalize(named).unwrap(),
        fs::canonicalize(&file).unwrap()
    );
    for seen in [None, Some("checking"), Some("silent")] {
        let press = agent.is_pressed(&case, &case.own, seen).await;
        let answer = press.await.unwrap();
        is_told(&answer, "payer_unknown");
        assert!(!answer.to_string().contains(&value), "{answer}");
        case.nobody_launched();
    }
    assert!(!row.to_string().contains(&value), "{row}");
    assert_eq!(questions(&case.own), asked, "the client cannot tell");
    let mut window = case.core.owner().await;
    let topics = json!({"topics": ["core"]});
    ok(&window.req("events.subscribe", topics).await);
    let press = agent.is_pressed(&case, &case.own, Some(read)).await;
    case.come_back(&[&agent]).await;
    ok(&press.await.unwrap());
    agent.waits_no_more(&mut owner).await;
    // An open window hears that the row is over without asking.
    while window.read().await["name"] != "core.updated" {}
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_setting_that_hides_who_pays_is_named_and_starts_nobody_unread_claude() {
    is_told_that_the_payer_is_hidden(AccountClient::ClaudeCode, "unknown").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_that_has_read_of_a_key_starts_also_where_a_setting_hides_who_pays() {
    is_told_that_the_payer_is_hidden(AccountClient::ClaudeCode, "key").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_setting_that_hides_who_pays_is_named_and_starts_nobody_unread_codex() {
    is_told_that_the_payer_is_hidden(AccountClient::Codex, "unknown").await;
}

/// Event: the person closes adehq while a press still waits for the client. The press starts nobody, and
/// the agent comes back once at the next opening.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_close_ends_a_press_that_waits_and_keeps_its_agent() {
    // Nobody cuts off the question of a client that can renew the sign-in there.
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        return;
    }
    let mut case = Case::of_a_window(AccountClient::ClaudeCode).await;
    let agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    hangs_at_the_opening(&mut case).await;
    let press = agent.is_pressed(&case, &case.own, Some("checking")).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let _again = case.closes().await;
    let answer = press.await.unwrap();
    println!("the press that a close ended: {answer}");
    assert!(answer["error"].is_object(), "{answer}");
    case.nobody_launched();
    case.core.restart();
    answers(&case);
    case.come_back(&[&agent]).await;
    assert_eq!(agent.line(&case.core).await, "continued");
}

/// Event: of three agents one has gone on, one is still checked and one stands by a key. The one that
/// needs the person comes first and the one that goes on last, whatever the order of the tabs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_rows_begin_with_the_agent_that_needs_the_person() {
    let mut case = Case::of_a_window(AccountClient::ClaudeCode).await;
    let quiet = case.core.project("quiet");
    let both = [(&case.own, None), (&case.other, None)];
    plan(&case.core, &quiet, &both, &[], false);
    let free = Resting::in_project(&case, &quiet, "free", &case.own).await;
    let checked = Resting::in_project(&case, &quiet, "checked", &case.other).await;
    let keyed = Resting::new(&case, "keyed", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.other, Now::Plan);
    case.since_the_reading(&case.own, Now::ProjectKey);
    fs::write(case.other.home.join(HANGS), "").unwrap();
    case.core.restart();
    let mut owner = case.core.owner().await;
    case.come_back(&[&free]).await;
    assert_eq!(free.line(&case.core).await, "continued");
    let shown = rows(&mut owner, "restore_summary").await;
    let states: Vec<_> = shown.iter().map(|row| row["state"].clone()).collect();
    assert_eq!(states, ["unavailable", WAITS[0], "continued"], "{shown:?}");
    assert_eq!(shown[0]["role_id"], keyed.started["role"]["id"]);
    assert_eq!(shown[1]["role_id"], checked.started["role"]["id"]);
    fs::remove_file(case.other.home.join(HANGS)).unwrap();
    case.come_back(&[&checked]).await;
}

/// Event: the row still says that the client is silent, and adehq has the client's word by now: the
/// plan pays. Nothing worse than the row said stands in the way, so the session goes on once and no
/// second press is asked for. adehq has begun its own start before the press here, so adehq wins, and
/// the press is told that the agent has started. `is_left_to_an_admitted_press` has the other order.
async fn needs_one_press_where_the_plan_pays(client: AccountClient) {
    let mut case = Case::of_a_window(client).await;
    let agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    signs_in_with(&case, methods(client).0);
    hangs_at_the_opening(&mut case).await;
    let mut owner = case.core.owner().await;
    agent.is_silent(&case, &mut owner).await;
    let held = case.core.service().hold_outcome();
    answers(&case);
    is_held(&held).await;
    assert_eq!(agent.shown(&mut owner).await.as_deref(), Some(WAITS[1]));
    let press = agent.is_pressed(&case, &case.own, Some("silent")).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    is_let_go(&held).await;
    let answer = press.await.unwrap();
    println!("{client:?}, the press beside the plan's start: {answer}");
    assert_eq!(answer["error"]["code"], "generation_mismatch", "{answer}");
    case.come_back(&[&agent]).await;
    let row = agent.shown(&mut owner).await;
    assert!(!matches!(
        row.as_deref(),
        Some("payer_silent" | "unavailable")
    ));
    tokio::time::sleep(Duration::from_secs(2)).await;
    case.nobody_launched();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_press_is_enough_where_the_plan_pays_claude() {
    needs_one_press_where_the_plan_pays(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_press_is_enough_where_the_plan_pays_codex() {
    needs_one_press_where_the_plan_pays(AccountClient::Codex).await;
}

/// The generation of the agent's tab, running or not.
fn generation(case: &Case, agent: &Resting) -> i64 {
    let stored = "SELECT generation FROM terminals WHERE id = ?1";
    let id = agent.started["terminal"]["id"].as_str();
    (case.core.db().query_row(stored, [id], |row| row.get(0))).unwrap()
}

/// The client's word on who pays has come to adehq.
async fn is_answered(case: &Case) {
    let service = case.core.service();
    let ended = service.payer_answers(&case.own.id);
    answers(case);
    wait("the client's word", || {
        (service.payer_answers(&case.own.id) > ended).then_some(())
    })
    .await;
}

/// Event: a press on a silent row is admitted and has not started the agent yet, and just then the client
/// names the plan. adehq leaves the agent to the press, however often it looks, and the press starts it
/// once.
async fn is_left_to_an_admitted_press(client: AccountClient) {
    let mut case = Case::of_a_window(client).await;
    let agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    signs_in_with(&case, methods(client).0);
    hangs_at_the_opening(&mut case).await;
    let mut owner = case.core.owner().await;
    agent.is_silent(&case, &mut owner).await;
    let admitted = case.core.service().hold_press();
    let (seen, ends_by) = (Some("silent"), Duration::from_secs(30));
    let press = agent
        .is_pressed_within(&case, &case.own, seen, ends_by)
        .await;
    is_held(&admitted).await;
    is_answered(&case).await;
    // Several looks, one a second, with the plan's word there.
    tokio::time::sleep(Duration::from_secs(4)).await;
    case.nobody_launched();
    assert_eq!(generation(&case, &agent), 1, "{client:?}");
    assert!(!press.is_finished(), "{client:?}: the press is held");
    admitted.released.store(true, Ordering::SeqCst);
    case.come_back(&[&agent]).await;
    let answer = press.await.unwrap();
    assert_eq!(ok(&answer)["terminal"]["generation"], 2, "{answer}");
    agent.waits_no_more(&mut owner).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    case.nobody_launched();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn adehq_starts_nobody_beside_an_admitted_press_claude() {
    is_left_to_an_admitted_press(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn adehq_starts_nobody_beside_an_admitted_press_codex() {
    is_left_to_an_admitted_press(AccountClient::Codex).await;
}

/// Another start keeps the project's turn until the sender is dropped, by a failed case as well.
fn keeps_the_turn(case: &Case) -> mpsc::Sender<()> {
    let operations = (case.core.service().pty).project_role_operations(&case.project);
    let (free, freed) = mpsc::channel::<()>();
    let (keep, kept) = mpsc::channel();
    thread::spawn(move || {
        let _project = operations.lock().unwrap();
        keep.send(()).unwrap();
        let _ = freed.recv();
    });
    kept.recv_timeout(BOUND).unwrap();
    free
}

/// Event: a press on a silent row is admitted at once and waits for its project's turn. Meanwhile the
/// question that still runs names a key, or a setting hides who pays (`worse`: the word for it). The
/// person has not read of that, so the press starts nobody and the row says why. The next press has read
/// it and starts the agent.
async fn is_told_of_what_came_in_line(client: AccountClient, worse: &str) {
    let mut case = Case::of_a_window(client).await;
    let agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    let (by_plan, keys) = methods(client);
    signs_in_with(&case, if worse == "key" { keys[0] } else { by_plan });
    hangs_at_the_opening(&mut case).await;
    let mut owner = case.core.owner().await;
    agent.is_silent(&case, &mut owner).await;
    let turn = keeps_the_turn(&case);
    // It only says when the press has been admitted.
    let admitted = case.core.service().hold_press();
    admitted.released.store(true, Ordering::SeqCst);
    let (seen, ends_by) = (Some("silent"), Duration::from_secs(30));
    let press = agent
        .is_pressed_within(&case, &case.own, seen, ends_by)
        .await;
    is_held(&admitted).await;
    if worse == "key" {
        is_answered(&case).await;
    } else {
        sends_the_work_to(&case, "https://fixture.invalid");
    }
    assert!(!press.is_finished(), "{client:?}: the press is in line");
    case.nobody_launched();
    drop(turn);
    let answer = press.await.unwrap();
    if worse == "key" {
        is_told(&answer, "key_pays");
        let row = agent.row(&mut owner).await.expect("its row");
        assert_eq!(row["reason"], "key", "{row}");
    } else {
        is_told(&answer, "payer_unknown");
        let row = agent.row(&mut owner).await.expect("its row");
        assert_eq!(row["state"], "payer_hidden", "{row}");
        answers(&case);
    }
    case.nobody_launched();
    assert_eq!(generation(&case, &agent), 1, "{client:?}");
    let press = agent.is_pressed(&case, &case.own, Some(worse)).await;
    case.come_back(&[&agent]).await;
    ok(&press.await.unwrap());
    agent.waits_no_more(&mut owner).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    case.nobody_launched();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_named_while_a_press_is_in_line_starts_nobody_claude() {
    is_told_of_what_came_in_line(AccountClient::ClaudeCode, "key").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_named_while_a_press_is_in_line_starts_nobody_codex() {
    is_told_of_what_came_in_line(AccountClient::Codex, "key").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_setting_that_hides_who_pays_while_a_press_is_in_line_starts_nobody() {
    is_told_of_what_came_in_line(AccountClient::ClaudeCode, "unknown").await;
}

/// An open window reads the summary again only when it is told to. It ends once the agent's row is gone
/// from what the window has read.
async fn is_followed_to_its_end(case: &Case, agent: &Resting) -> tokio::task::JoinHandle<()> {
    let (mut window, mut page) = (case.core.owner().await, case.core.owner().await);
    let topics = json!({"topics": ["core"]});
    ok(&window.req("events.subscribe", topics).await);
    let own = agent.started["role"]["id"].clone();
    tokio::spawn(async move {
        loop {
            if window.read().await["name"] == "core.updated" {
                let read = rows(&mut page, "restore_summary").await;
                if read.iter().all(|row| row["role_id"] != own) {
                    return;
                }
            }
        }
    })
}

/// Event: the person starts an agent of a silent row while its client still hangs, and no look at the
/// rows comes. The start itself ends the row and tells the open window. A press that was refused before
/// that has ended nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_from_a_silent_row_ends_the_row_at_once() {
    let mut case = Case::of_a_window(AccountClient::ClaudeCode).await;
    let agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    hangs_at_the_opening(&mut case).await;
    let mut owner = case.core.owner().await;
    agent.is_silent(&case, &mut owner).await;
    case.core.service().hold_rows();
    // A form that showed another account.
    let tried = json!({"role_id": agent.started["role"]["id"], "expect_generation": 1, "grace_ms": 0,
        "session": "resume", "account_id": case.own.id, "expect_account_id": case.other.id,
        "payer_seen": "silent"});
    let refused = owner
        .mutation("agent.relaunch", tried, Uuid::now_v7())
        .await;
    is_told(&refused, "account_changed");
    assert_eq!(agent.shown(&mut owner).await.as_deref(), Some(WAITS[1]));
    case.nobody_launched();

    let window = is_followed_to_its_end(&case, &agent).await;
    let press = agent.is_pressed(&case, &case.own, Some("silent")).await;
    case.come_back(&[&agent]).await;
    ok(&press.await.unwrap());
    assert_eq!(agent.shown(&mut owner).await, None);
    assert!(rows(&mut owner, "held_agents").await.is_empty());
    let told = tokio::time::timeout(BOUND, window).await;
    assert!(
        matches!(told, Ok(Ok(()))),
        "the open window still shows the row"
    );
    answers(&case);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(agent.shown(&mut owner).await, None);
    case.nobody_launched();
}

/// How the list of the accounts shows the sign-in of the agent's account.
async fn shown_method(case: &Case, owner: &mut Client) -> Value {
    let listed = owner.req("account.list", json!({})).await;
    let accounts = ok(&listed)["accounts"].as_array().unwrap();
    let own = accounts.iter().find(|one| one["id"] == json!(case.own.id));
    own.unwrap()["sign_in"]["method"].clone()
}

/// Event: the person starts the agent from a silent row, and only then the client names a key. The agent
/// works on by the person's word. The account shows the key at once, in the open window and in the list.
async fn shows_a_key_named_after_the_start(client: AccountClient) {
    let mut case = Case::of_a_window(client).await;
    let agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    let (by_plan, keys) = methods(client);
    signs_in_with(&case, keys[0]);
    hangs_at_the_opening(&mut case).await;
    let mut owner = case.core.owner().await;
    agent.is_silent(&case, &mut owner).await;
    let press = agent.is_pressed(&case, &case.own, Some("silent")).await;
    case.come_back(&[&agent]).await;
    ok(&press.await.unwrap());
    assert_eq!(shown_method(&case, &mut owner).await, by_plan, "{client:?}");

    let mut window = case.core.owner().await;
    let topics = json!({"topics": ["accounts"]});
    ok(&window.req("events.subscribe", topics).await);
    is_answered(&case).await;
    let told = tokio::time::timeout(BOUND, async {
        loop {
            // Longer than the bound around it, which names what is missing.
            let event = window.read_within(2 * BOUND).await;
            let account = &event["data"]["account"];
            if event["name"] == "account.updated"
                && account["id"] == json!(case.own.id)
                && account["sign_in"]["method"] == keys[0]
            {
                return;
            }
        }
    });
    let told = told.await;
    assert!(
        told.is_ok(),
        "{client:?}: no open window heard of the key, the account still stands as {:?}",
        said(&case.core, &case.own)
    );
    assert_eq!(shown_method(&case, &mut owner).await, keys[0], "{client:?}");
    assert_eq!(generation(&case, &agent), 2, "{client:?}");
    assert_eq!(agent.shown(&mut owner).await, None, "{client:?}");
    case.nobody_launched();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_named_after_a_pressed_start_is_shown_at_the_account_claude() {
    shows_a_key_named_after_the_start(AccountClient::ClaudeCode).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_named_after_a_pressed_start_is_shown_at_the_account_codex() {
    shows_a_key_named_after_the_start(AccountClient::Codex).await;
}

/// Event: nobody was signed in when adehq was opened again. The person signs in, and now the client says
/// nothing. Both rows of the account say that it is silent, by the first press on one of them or by
/// adehq's own next question. The press that has read so starts its agent, once.
async fn is_silent_after_the_sign_in(by_press: bool) {
    let client = AccountClient::ClaudeCode;
    let mut case = Case::of_a_window(client).await;
    let pressed = Resting::new(&case, "pressed", &case.own).await;
    let other = Resting::new(&case, "other", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    let says = case.own.home.join(CLAUDE_SIGNED_IN_WITH);
    fs::write(&says, NAMES_NOBODY).unwrap();
    case.core.restart();
    let service = case.core.service();
    let mut owner = case.core.owner().await;
    for agent in [&pressed, &other] {
        assert_eq!(agent.line(&case.core).await, "unavailable");
        let row = agent.row(&mut owner).await.unwrap();
        assert_eq!(row["reason"], "signed_out", "{row}");
    }
    if by_press {
        // adehq's own next question is far away.
        service.age_reopened(-10 * MINUTE);
    }
    *case.answer.lock().unwrap() = Some("silent");
    fs::write(&says, methods(client).0).unwrap();
    if by_press {
        let press = pressed.is_pressed(&case, &case.own, None).await;
        is_told(&press.await.unwrap(), "payer_unanswered");
    } else {
        service.age_reopened(MINUTE);
    }
    for agent in [&pressed, &other] {
        agent.is_shown_as(&mut owner, WAITS[1]).await;
    }
    case.nobody_launched();
    let press = pressed.is_pressed(&case, &case.own, Some("silent")).await;
    case.come_back(&[&pressed]).await;
    ok(&press.await.unwrap());
    pressed.waits_no_more(&mut owner).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(other.shown(&mut owner).await.as_deref(), Some(WAITS[1]));
    case.nobody_launched();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_is_silent_after_the_sign_in_is_named_by_a_press() {
    is_silent_after_the_sign_in(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_is_silent_after_the_sign_in_is_named_by_adehqs_own_question() {
    is_silent_after_the_sign_in(false).await;
}

/// Event: a press waits for the client. The same request comes once more, as after a lost connection, and
/// so does a second press. The agent starts once: the repeated request gets the answer of the first one,
/// and the second press is told that the agent has started meanwhile.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_repeated_request_and_a_second_press_start_the_agent_once() {
    let client = AccountClient::ClaudeCode;
    let mut case = Case::of_a_window(client).await;
    let agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    signs_in_with(&case, methods(client).0);
    let asked = hangs_at_the_opening(&mut case).await;
    let press = json!({"role_id": agent.started["role"]["id"], "expect_generation": 1,
        "grace_ms": 0, "session": "resume", "account_id": case.own.id, "payer_seen": "checking"});
    let first = Uuid::now_v7();
    let mut presses = Vec::new();
    for id in [first, first, Uuid::now_v7()] {
        let (mut owner, press) = (case.core.owner().await, press.clone());
        presses.push(tokio::spawn(async move {
            owner.mutation("agent.relaunch", press, id).await
        }));
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    assert!(
        presses.iter().all(|press| !press.is_finished()),
        "they wait"
    );
    case.nobody_launched();
    answers(&case);
    case.come_back(&[&agent]).await;
    let mut told = Vec::new();
    for press in presses {
        told.push(press.await.unwrap());
    }
    println!("three requests: {told:?}");
    assert_eq!(ok(&told[0])["terminal"]["generation"], 2);
    assert_eq!(ok(&told[1])["terminal"]["generation"], 2);
    assert_eq!(told[2]["error"]["code"], "generation_mismatch");
    assert_eq!(questions(&case.own), asked, "one question for all of them");
    tokio::time::sleep(Duration::from_secs(2)).await;
    case.nobody_launched();
}

/// Event: three presses on one agent, one behind the other, and the client says nothing to anybody. The
/// question of the opening ends for the first one after 10 s, and the second asks for 15 s more. The last
/// one has waited 25 s for its turn when it asks, and its question alone would take it to 40 s. Each ends
/// within half a minute in all. Codex, since a Claude Code that is silent is not asked a second time while
/// it still runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_waits_for_half_a_minute_in_all() {
    let mut case = Case::of_a_window(AccountClient::Codex).await;
    let agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    let asked = hangs_at_the_opening(&mut case).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    let mut ends = Vec::new();
    for _ in 0..3 {
        let since = Instant::now();
        let (seen, ends_by) = (Some("checking"), Duration::from_secs(60));
        let press = agent
            .is_pressed_within(&case, &case.own, seen, ends_by)
            .await;
        ends.push(tokio::spawn(async move {
            (press.await.unwrap(), since.elapsed())
        }));
    }
    let mut longest = Duration::ZERO;
    for end in ends {
        let (answer, took) = end.await.unwrap();
        println!("a press on an agent of a silent client: {took:?}, {answer}");
        is_told(&answer, "payer_unanswered");
        assert!(took < Duration::from_secs(33), "{took:?}");
        longest = longest.max(took);
    }
    assert!(longest > Duration::from_secs(29), "{longest:?}");
    assert_eq!(
        questions(&case.own),
        asked + 2,
        "the last one has asked too"
    );
    case.nobody_launched();
    answers(&case);
}

/// Event: the person hands an agent that waits over to another account and has not confirmed that yet,
/// and its client names the plan. The old session does not start beside the handover. Once the person
/// has cancelled it, the session goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_handover_keeps_the_old_session_down() {
    let client = AccountClient::ClaudeCode;
    let mut case = Case::of_a_window(client).await;
    let agent = Resting::new(&case, "worker", &case.own).await;
    let _window = case.closes().await;
    case.since_the_reading(&case.own, Now::Plan);
    signs_in_with(&case, methods(client).0);
    hangs_at_the_opening(&mut case).await;
    pack_git(&case.core, true);
    let role = agent.started["role"]["id"].clone();
    let press = json!({"role_id": role, "expect_generation": 1, "session": "new", "wait_ms": 0,
        "account_id": case.other.id, "handover": {"note": "skip", "confirm": true}});
    let mut owner = case.core.owner().await;
    let handed = owner
        .mutation("agent.relaunch", press, Uuid::now_v7())
        .await;
    let handover = ok(&handed)["handover"].clone();
    assert_eq!(handover["phase"], "confirming", "{handover}");
    answers(&case);
    // Several looks, one a second, with the plan's word there.
    tokio::time::sleep(Duration::from_secs(6)).await;
    case.nobody_launched();
    let cancel = json!({"role_id": role, "action": "cancel", "handover_id": handover["id"]});
    let cancelled = owner
        .mutation("agent.handover_confirm", cancel, Uuid::now_v7())
        .await;
    ok(&cancelled);
    case.come_back(&[&agent]).await;
    assert_eq!(agent.line(&case.core).await, "continued");
}
