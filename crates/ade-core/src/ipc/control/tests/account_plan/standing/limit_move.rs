//! Claude Code at its usage limit goes on with another checked account, or keeps its own wait for
//! the reset (docs/contracts/accounts.md 5.2 and 5.3).
use super::{resumed::stopped, *};
use crate::{
    agents::{continuation, open_wait},
    notifications::Language,
    pty::tests_hook::Gate,
    wire::{
        accounts::LimitSource,
        agents::{RecoveryCause, STOP_CONTEXT_OP},
    },
};

mod before_stop;
mod charge_preview;
mod extra_usage;
mod restart_at_gate;
mod threshold;

/// What Claude Code reported in its own scenes at a limit (tests/fixtures/claude/README.md).
const RECORDED: &str = include_str!("../../../../../../tests/fixtures/claude/recorded-limit.jsonl");

/// Longer than the quiet that a stop needs in these cases, and several looks at the tab.
const LONG_ENOUGH: Duration = Duration::from_millis(2_500);

/// A reset as the status line gives it, in whole seconds.
fn in_an_hour() -> i64 {
    now() / 1_000 * 1_000 + 60 * MINUTE
}

/// A verified worker of the first account.
async fn worker(core: &Core, owner: &mut Client, pair: &Pair, key: &str) -> Role {
    let (started, launch) = core
        .launch(owner, &pair.project, &pair.first.id, key, "worker")
        .await;
    let terminal = started["terminal"].clone();
    let peer = verified_claude(core, &terminal, &launch, false).await;
    Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    }
}

async fn status_line(role: &mut Role, mut payload: Value) {
    payload["session_id"] = json!(role.launch.session);
    let line = json!({"t": "ntf", "op": "adapter.report", "args": {
        "terminal_id": role.terminal["id"], "generation": role.terminal["generation"],
        "source": "claude_statusline", "event": null, "payload": payload,
        "truncated": false, "payload_bytes": payload.to_string().len(),
    }});
    role.peer.send(&line).await;
}

/// The tab gets the reports of a recorded scene, with the reset of its limit at `reset`.
async fn play(role: &mut Role, scene: &str, reset: i64) {
    let rows = RECORDED
        .lines()
        .map(|row| serde_json::from_str::<Value>(row).unwrap());
    let mut played = 0;
    for mut row in rows.filter(|row| row["scene"] == scene) {
        let event = row["event"].as_str().unwrap().to_owned();
        let mut input = row["input"].take();
        if let Some(limits) = input.get_mut("rate_limits") {
            let later = reset / 1_000 - limits["five_hour"]["resets_at"].as_i64().unwrap();
            for window in limits.as_object_mut().unwrap().values_mut() {
                window["resets_at"] = json!(window["resets_at"].as_i64().unwrap() + later);
            }
        }
        match event.as_str() {
            // The case gives the session's own start, and the scene's end is no part of the stop.
            "SessionStart" | "SessionEnd" => continue,
            "status_line" => status_line(role, input).await,
            _ => role.reports(&event, input).await,
        }
        played += 1;
    }
    assert!(played > 0, "{scene} is recorded");
}

/// A turn begins, `during` happens in it, and the limit cuts it.
async fn stops(core: &Core, role: &mut Role, turn: &str, during: impl FnOnce(&Role)) {
    let prompt = json!({"prompt_id": turn, "prompt": "Go on"});
    role.reports("UserPromptSubmit", prompt).await;
    wait("the turn", || (role.state(core) == "running").then_some(())).await;
    during(role);
    let stop = json!({"prompt_id": turn, "error": "rate_limit"});
    role.reports("StopFailure", stop).await;
    wait("the stop at the limit", || {
        (limit_stop(core, role)["prompt"] == turn).then_some(())
    })
    .await;
}

/// The service refuses the message that the client in the dialogue has just got, and the client
/// says this of the five-hour window.
async fn stops_in_dialogue(
    core: &Core,
    role: &mut Role,
    refuse: &mpsc::Sender<Value>,
    (window, reset): (&str, i64),
) {
    let resets_at = reset / 1_000;
    let begun = |_: &Role| {
        let info = json!({
            "status": "rejected", "rateLimitType": "five_hour", "resetsAt": resets_at,
            "isUsingOverage": false,
            "unifiedWindows": {"five_hour": {"status": window, "resetsAt": resets_at}},
        });
        refuse.send(info).unwrap();
    };
    stops(core, role, "turn", begun).await;
}

/// The status line of this turn shows the window used up.
async fn shows_full(role: &mut Role, turn: &str, reset: i64) {
    let window = json!({"used_percentage": 100, "resets_at": reset / 1_000});
    let line = json!({"prompt_id": turn, "rate_limits": {"five_hour": window}});
    status_line(role, line).await;
}

fn limit_stop(core: &Core, role: &Role) -> Value {
    adapter(core, &role.terminal).unwrap()["limit_stop"].clone()
}

fn presses(core: &Core, role: &Role, keys: &[u8]) {
    let terminal = role.terminal["id"].as_str().unwrap();
    core.service().pty.test_type(terminal, keys);
}

/// The first message on the other account. A worker keeps its wait for the mail open.
fn told_to_go_on(_core: &Core, command: bool) -> String {
    let language = Language::English;
    let cut = if command {
        " A command of yours that was still running was stopped by the move: check how far it \
         got, and start it again if you still need it."
    } else {
        ""
    };
    let line = continuation::line(RecoveryCause::Reset, language);
    format!("{line}{cut} {}", open_wait::addition(language))
}

fn stays_where_it_is(core: &Core, role: &Role) {
    let key = &role.id;
    assert!(
        terminal_generation(core, &role.terminal, 1).is_some(),
        "{key}"
    );
    assert_eq!(role.state(core), "at_limit", "{key}");
    let moves = move_states(core, &role.terminal);
    assert!(moves.is_empty(), "{key}: {moves:?}");
}

/// The agent answers on the account it was moved to, which ends the move.
async fn arrives(core: &Core, role: &Role, next: &Launch) -> Client {
    let current = json!({"id": role.terminal["id"], "generation": 2});
    let peer = verified_claude(core, &current, next, true).await;
    wait("the end of the move", || {
        (move_states(core, &role.terminal) == ["done"]).then_some(())
    })
    .await;
    peer
}

/// The account and the reset that the windows show for an agent which the core moved from its limit.
async fn shown_move(owner: &mut Client, pair: &Pair, role: &Role) -> Value {
    let listed = owner
        .req("terminal.list", json!({"project_id": pair.project}))
        .await;
    let tabs = ok(&listed)["terminals"].as_array().unwrap();
    let tab = tabs.iter().find(|tab| tab["id"] == role.terminal["id"]);
    tab.unwrap()["limit_move"].clone()
}

/// What the core recorded each time it found no account for this tab, and whether that still stands.
fn blocks(core: &Core, role: &Role) -> Vec<(Value, bool)> {
    let db = core.db();
    let mut rows = db
        .prepare(
            "SELECT skipped, cleared_at IS NULL FROM account_move_blocks
             WHERE terminal_id = ?1 ORDER BY created_at",
        )
        .unwrap();
    rows.query_map([role.terminal["id"].as_str()], |row| {
        let skipped: String = row.get(0)?;
        Ok((serde_json::from_str(&skipped).unwrap(), row.get(1)?))
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

/// The account that was left out, once the core has found none.
async fn left_out(core: &Core, role: &Role) -> (Value, Value) {
    let found = || Some(blocks(core, role).pop()?.0);
    let skipped = wait("the reason why nothing moved", found).await;
    assert_eq!(skipped.as_array().unwrap().len(), 1, "{skipped}");
    let skip = &skipped[0];
    (skip["account_id"].clone(), skip["reason"].clone())
}

/// Claude Code reports the same beside its open menu and in its own wait for the reset. A letter in
/// that wait begins one more turn, which stops at the limit as well.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_at_its_limit_goes_on_with_the_other_account_and_is_told_to() {
    for scene in ["menu_open", "waits", "letter_in_the_wait"] {
        let core = looks_often("");
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
        let mut role = worker(&core, &mut owner, &pair, "worker").await;
        let reset = in_an_hour();
        play(&mut role, scene, reset).await;

        let next = last_launch(&core);
        assert_resume(&next, &pair.second, &role.launch);
        let told = told_to_go_on(&core, false);
        assert_eq!(first_message(&next), Some(told.as_str()), "{scene}");
        let _peer = arrives(&core, &role, &next).await;
        let lost: String = core
            .db()
            .query_row("SELECT lost FROM account_moves", [], |row| row.get(0))
            .unwrap();
        assert_eq!(lost, r#"["pending_continuation"]"#, "{scene}");
        untyped(&role);
        assert_no_launch(&core);

        // The overview tells it until the limit that the agent left has reset.
        let shown = json!({"from_account_id": pair.first.id, "resets_at": timestamp(reset)});
        assert_eq!(shown_move(&mut owner, &pair, &role).await, shown, "{scene}");
        under_lock(&core, || {
            let passed = "UPDATE account_departures SET until = ?1";
            assert_eq!(core.db().execute(passed, [now() - 1]).unwrap(), 1);
        });
        assert!(shown_move(&mut owner, &pair, &role).await.is_null());
    }
}

/// In adehq's dialogue Claude Code draws no status line and has no wait of its own: its stream says
/// which window is used up. A 429 can come while the windows are open.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dialogue_at_its_limit_goes_on_with_the_other_account_when_its_own_window_is_used_up() {
    for (window, room) in [("rejected", true), ("rejected", false), ("allowed", true)] {
        let core = looks_often("");
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
        let Some(dialogue) = Dialogue::install(&core).await else {
            return;
        };
        let (refuse, refusals) = mpsc::channel();
        *dialogue.refusals.lock().unwrap() = Some(refusals);
        let args = json!({
            "project_id": pair.project, "client": "claude_code", "managed": true,
            "role": {"key": "dev", "title": "dev"}, "cwd": {"kind": "project"},
            "control": {"set": "worker"},
        });
        let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        let started = ok(&response).clone();
        let launch = dialogue.launch();
        assert_home(&launch, &pair.first);
        let terminal = started["terminal"].clone();
        let peer = verified_claude(&core, &terminal, &launch, false).await;
        let mut role = Role {
            id: started["role"]["id"].clone(),
            terminal,
            launch,
            peer,
        };
        if !room {
            pair.second.reading(&core, 100, in_an_hour());
        }

        let turn = json!({"kind": "submit", "id": "8d3f2f1e-4c5b-4a6d-9e7f-0a1b2c3d4e5f",
                          "text": "Fix the build"});
        let args = json!({"terminal_id": role.terminal["id"], "expect_generation": 1,
                          "action": turn});
        ok(&owner.req("dialogue.turn", args).await);
        wait("the message", || (dialogue.told() == 1).then_some(())).await;
        let reset = in_an_hour();
        stops_in_dialogue(&core, &mut role, &refuse, (window, reset)).await;
        *dialogue.refusals.lock().unwrap() = None;

        if window == "allowed" || !room {
            if room {
                tokio::time::sleep(LONG_ENOUGH).await;
                assert!(blocks(&core, &role).is_empty());
            } else {
                let full = (json!(pair.second.id), json!("reading_full"));
                assert_eq!(left_out(&core, &role).await, full);
            }
            stays_where_it_is(&core, &role);
            assert!(dialogue.launches.lock().unwrap().try_recv().is_err());
            assert_eq!(dialogue.told(), 1);
            continue;
        }
        let next = dialogue.launch();
        assert_resume(&next, &pair.second, &role.launch);
        let _peer = arrives(&core, &role, &next).await;
        wait("the line", || (dialogue.told() == 2).then_some(())).await;
        let line = continuation::line(RecoveryCause::Reset, Language::English);
        assert_eq!(
            dialogue.told.lock().unwrap()[1]["message"]["content"],
            line.as_str()
        );
        let lost: String = core
            .db()
            .query_row("SELECT lost FROM account_moves", [], |row| row.get(0))
            .unwrap();
        assert_eq!(lost, "[]");
        let shown = json!({"from_account_id": pair.first.id, "resets_at": timestamp(reset)});
        assert_eq!(shown_move(&mut owner, &pair, &role).await, shown);
    }
}

/// A worker in adehq's dialogue on the first account.
async fn in_dialogue(core: &Core, owner: &mut Client, pair: &Pair, dialogue: &Dialogue) -> Role {
    let args = json!({
        "project_id": pair.project, "client": "claude_code", "managed": true,
        "role": {"key": "dev", "title": "dev"}, "cwd": {"kind": "project"},
        "control": {"set": "worker"},
    });
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&response).clone();
    let launch = dialogue.launch();
    assert_home(&launch, &pair.first);
    let terminal = started["terminal"].clone();
    let peer = verified_claude(core, &terminal, &launch, false).await;
    Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    }
}

async fn asks(owner: &mut Client, role: &Role, action: Value) -> Value {
    let args = json!({"terminal_id": role.terminal["id"],
        "expect_generation": role.terminal["generation"], "action": action});
    ok(&owner.req("dialogue.turn", args).await).clone()
}

/// The person sends this message, the `n`th of the case.
async fn says(owner: &mut Client, role: &Role, n: u8, text: &str) -> Value {
    let id = format!("8d3f2f1e-4c5b-4a6d-9e7f-0a1b2c3d4e{n:02x}");
    asks(
        owner,
        role,
        json!({"kind": "submit", "id": id, "text": text}),
    )
    .await
}

/// The first message comes to the limit. The second one was written by then and waits.
async fn waits_at_its_limit(
    core: &Core,
    owner: &mut Client,
    role: &mut Role,
    dialogue: &Dialogue,
) -> i64 {
    let (refuse, refusals) = mpsc::channel();
    *dialogue.refusals.lock().unwrap() = Some(refusals);
    says(owner, role, 1, "Fix the build").await;
    wait("the message", || (dialogue.told() == 1).then_some(())).await;
    says(owner, role, 2, "Then the tests").await;
    let reset = in_an_hour();
    stops_in_dialogue(core, role, &refuse, ("rejected", reset)).await;
    *dialogue.refusals.lock().unwrap() = None;
    reset
}

/// The word of the client and its hook have both come.
async fn is_proved(core: &Core, role: &Role) {
    wait("the proof of the limit", || {
        let limit = &adapter(core, &role.terminal)?["binding"]["limit"];
        (limit["kind"] == "usage_limit").then_some(())
    })
    .await;
}

/// The person starts the session again on its account, without a word.
async fn starts_again(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    role: Role,
    dialogue: &Dialogue,
) -> Role {
    five_hour(core, &pair.first, (2, now() + 300 * MINUTE), now());
    let args = json!({"role_id": role.id, "expect_generation": role.terminal["generation"],
        "session": "resume", "grace_ms": 0});
    let answer = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    let terminal = ok(&answer)["terminal"].clone();
    let launch = dialogue.launch();
    assert_resume(&launch, &pair.first, &role.launch);
    let peer = verified_claude(core, &terminal, &launch, true).await;
    let role = Role {
        terminal,
        launch,
        peer,
        ..role
    };
    wait("the limit of the session", || {
        (role.state(core) == "at_limit").then_some(())
    })
    .await;
    role
}

/// What the client was told, in order.
fn told(dialogue: &Dialogue) -> Vec<String> {
    let told = dialogue.told.lock().unwrap();
    told.iter()
        .map(|frame| frame["message"]["content"].as_str().unwrap().to_owned())
        .collect()
}

/// The agent goes on with the second account, which gets the waiting message once.
async fn gets_the_message_there(
    core: &Core,
    pair: &Pair,
    role: &Role,
    dialogue: &Dialogue,
    text: &str,
) {
    let next = dialogue.launch();
    assert_resume(&next, &pair.second, &role.launch);
    let generation = role.terminal["generation"].as_u64().unwrap();
    let terminal = json!({"id": role.terminal["id"], "generation": generation + 1});
    let _peer = verified_claude(core, &terminal, &next, true).await;
    wait("the message there", || {
        (told(dialogue).last()? == text).then_some(())
    })
    .await;
    wait("the end of the move", || {
        (move_states(core, &role.terminal) == ["done"]).then_some(())
    })
    .await;
    let sent = told(dialogue).iter().filter(|one| *one == text).count();
    assert_eq!(sent, 1);
}

/// The hint needs another account in the plan, even if its own window is full today.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dialogue_hold_offers_a_move_only_with_another_account_in_the_plan() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    core.service().pty.test_queue_turn_gates();
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let mut role = in_dialogue(&core, &mut owner, &pair, &dialogue).await;
    let reset = waits_at_its_limit(&core, &mut owner, &mut role, &dialogue).await;
    is_proved(&core, &role).await;
    pair.second.reading(&core, 100, reset);
    let accounts = [(&pair.first, None), (&pair.second, None)];
    for (count, may_move) in [(1, false), (2, true)] {
        plan(&core, &pair.project, &accounts[..count], &[], true);
        let shown = asks(&mut owner, &role, json!({"kind": "status"})).await;
        let hold = json!({"until": timestamp(reset), "may_move": may_move});
        assert_eq!(shown["hold"], hold, "{shown}");
    }
}

/// The person's message is held at the limit, through a restart of adehq as through a stop and a
/// start, and a move by hand takes it along.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_held_at_the_limit_outlives_a_restart_and_goes_out_once() {
    for event in ["restart", "stop"] {
        let (mut core, _vendor, mut owner, pair) = fixture().await;
        core.service().pty.test_queue_turn_gates();
        let Some(dialogue) = Dialogue::install(&core).await else {
            return;
        };
        let mut role = in_dialogue(&core, &mut owner, &pair, &dialogue).await;
        let reset = waits_at_its_limit(&core, &mut owner, &mut role, &dialogue).await;
        is_proved(&core, &role).await;
        let hold = json!({"until": timestamp(reset), "may_move": false});
        let status = || json!({"kind": "status"});
        let shown = asks(&mut owner, &role, status()).await;
        assert_eq!(shown["hold"], hold, "{shown}");
        assert_eq!(shown["waiting"][0]["text"], "Then the tests", "{shown}");

        if event == "restart" {
            core.restart();
            owner = core.owner().await;
            core.service().pty.test_queue_turn_gates();
        } else {
            stopped(&mut owner, &role).await;
            let shown = asks(&mut owner, &role, status()).await;
            assert_eq!(shown["waiting"][0]["text"], "Then the tests", "{shown}");
            assert_eq!(shown["hold"], Value::Null, "{shown}");
        }
        role = starts_again(&core, &mut owner, &pair, role, &dialogue).await;
        let shown = asks(&mut owner, &role, status()).await;
        assert_eq!(shown["hold"], hold, "{event}: {shown}");
        tokio::time::sleep(LONG_ENOUGH).await;
        assert_eq!(told(&dialogue), ["Fix the build"], "{event}");

        pair.second.reading(&core, 10, now() + 60 * MINUTE);
        let args = json!({"terminal_id": role.terminal["id"], "to_account_id": pair.second.id,
            "expect_generation": role.terminal["generation"]});
        ok(&owner.mutation("account.move", args, Uuid::now_v7()).await);
        gets_the_message_there(&core, &pair, &role, &dialogue, "Then the tests").await;
    }
}

/// A new session has no conversation to go on with. Only the message the person
/// chooses is admitted, and the lost withdrawal is recoverable after a core restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_dialogue_offers_each_waiting_message_without_sending_it() {
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    core.service().pty.test_queue_turn_gates();
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let mut role = in_dialogue(&core, &mut owner, &pair, &dialogue).await;
    waits_at_its_limit(&core, &mut owner, &mut role, &dialogue).await;
    is_proved(&core, &role).await;
    says(&mut owner, &role, 3, "Write the summary").await;
    let status = || json!({"kind": "status"});
    let before = asks(&mut owner, &role, status()).await;
    assert_eq!(before["waiting"].as_array().unwrap().len(), 2);
    assert_eq!(role.state(&core), "at_limit");
    stopped(&mut owner, &role).await;
    five_hour(&core, &pair.first, (2, now() + 300 * MINUTE), now());
    let args = json!({
        "role_id": role.id, "expect_generation": role.terminal["generation"],
        "session": "new", "managed": true, "account_id": pair.first.id,
    });
    let answer = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    role.terminal = ok(&answer)["terminal"].clone();
    let launch = dialogue.launch();
    assert_ne!(role.launch.session, launch.session);
    role.peer = verified_claude(&core, &role.terminal, &launch, false).await;
    role.launch = launch;
    let shown = asks(&mut owner, &role, status()).await;
    assert_eq!(shown["queued"], 0, "{shown}");
    for n in 0..2 {
        let row = &shown["waiting"][n];
        assert_eq!(row["previous"], true, "{shown}");
        assert_eq!(row["id"], before["waiting"][n]["id"]);
        assert_eq!(row["text"], before["waiting"][n]["text"]);
    }
    // A fresh message has a turn of its own. Neither older message goes first.
    says(&mut owner, &role, 4, "Read the project").await;
    wait("the new turn", || (dialogue.told() >= 2).then_some(())).await;
    assert_eq!(told(&dialogue), ["Fix the build", "Read the project"]);
    let take = json!({"kind":"take_waiting", "id":shown["waiting"][0]["id"],
        "claim":"8d3f2f1e-4c5b-4a6d-9e7f-0a1b2c3d4e05"});
    asks(&mut owner, &role, take.clone()).await;
    let send = json!({"kind":"send_waiting", "id":shown["waiting"][1]["id"]});
    asks(&mut owner, &role, send.clone()).await;
    wait("the chosen turn", || (dialogue.told() >= 3).then_some(())).await;
    let repeat = asks(&mut owner, &role, send).await;
    assert_eq!(repeat["submission"]["id"], shown["waiting"][1]["id"]);
    stopped(&mut owner, &role).await;
    core.restart();
    owner = core.owner().await;
    let recovered = asks(&mut owner, &role, take).await;
    assert_eq!(recovered["withdrawn"]["text"], "Then the tests");
    assert!(recovered["waiting"].is_null());
    assert_eq!(
        told(&dialogue),
        ["Fix the build", "Read the project", "Write the summary"]
    );
}

/// The line that says what became of the session comes before what the person wrote meanwhile.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_that_waits_at_the_limit_follows_the_line_to_the_other_account() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let mut role = in_dialogue(&core, &mut owner, &pair, &dialogue).await;
    waits_at_its_limit(&core, &mut owner, &mut role, &dialogue).await;
    gets_the_message_there(&core, &pair, &role, &dialogue, "Then the tests").await;
    let line = continuation::line(RecoveryCause::Reset, Language::English);
    assert_eq!(
        told(&dialogue),
        ["Fix the build", line.as_str(), "Then the tests"]
    );
}

/// The plan leaves an agent alone that a person stopped at its limit. Their next message is held
/// and puts it back under the plan, so the other account gets it and this one refuses nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_message_puts_an_agent_that_a_person_stopped_back_under_the_plan() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    core.service().pty.test_queue_turn_gates();
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let mut role = in_dialogue(&core, &mut owner, &pair, &dialogue).await;
    waits_at_its_limit(&core, &mut owner, &mut role, &dialogue).await;
    is_proved(&core, &role).await;
    let id = "8d3f2f1e-4c5b-4a6d-9e7f-0a1b2c3d4e02";
    let taken = asks(&mut owner, &role, json!({"kind": "withdraw", "id": id})).await;
    assert_eq!(taken["withdrawn"]["text"], "Then the tests", "{taken}");
    stopped(&mut owner, &role).await;
    role = starts_again(&core, &mut owner, &pair, role, &dialogue).await;
    pair.second.reading(&core, 10, now() + 60 * MINUTE);
    let accounts = [(&pair.first, None), (&pair.second, None)];
    approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
    plan(&core, &pair.project, &accounts, &[], true);
    tokio::time::sleep(LONG_ENOUGH).await;
    stays_where_it_is_now(&core, &role, &dialogue);

    says(&mut owner, &role, 3, "Go on with the tests").await;
    gets_the_message_there(&core, &pair, &role, &dialogue, "Go on with the tests").await;
    let told = told(&dialogue);
    let taken_back = told.iter().any(|one| one == "Then the tests");
    assert!(!taken_back, "{told:?}");
}

fn stays_where_it_is_now(core: &Core, role: &Role, dialogue: &Dialogue) {
    assert_eq!(role.state(core), "at_limit");
    assert!(move_states(core, &role.terminal).is_empty());
    assert!(dialogue.launches.lock().unwrap().try_recv().is_err());
    assert_eq!(told(dialogue), ["Fix the build"]);
}

/// The launch of another role holds the project's order meanwhile, so the move cannot be written
/// down as done. The agent stays on its new account all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_moved_agent_is_asked_for_its_wait_while_another_role_still_starts() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
    let mut role = worker(&core, &mut owner, &pair, "worker").await;
    play(&mut role, "menu_open", in_an_hour()).await;
    let next = last_launch(&core);

    let order = core.service().pty.project_role_operations(&pair.project);
    let (holds, held) = mpsc::channel();
    let (through, ends) = mpsc::channel::<()>();
    let other = thread::spawn(move || {
        let _order = order.lock().unwrap();
        holds.send(()).unwrap();
        let _ = ends.recv();
    });
    held.recv_timeout(BOUND).unwrap();

    let current = json!({"id": role.terminal["id"], "generation": 2});
    let mut peer = verified_claude(&core, &current, &next, true).await;
    let begins = json!({"hook_event_name": "UserPromptSubmit", "session_id": next.session,
        "prompt": told_to_go_on(&core, false)});
    hook(&mut peer, &current, "UserPromptSubmit", begins).await;
    let args = json!({"terminal_id": current["id"], "generation": 2, "session_id": next.session});
    let asked = peer.req(STOP_CONTEXT_OP, args).await;
    assert_eq!(move_states(&core, &role.terminal), ["verifying"]);
    assert_eq!(ok(&asked)["text"], open_wait::REQUEST, "{asked}");

    drop(through);
    other.join().unwrap();
    wait("the end of the move", || {
        (move_states(&core, &role.terminal) == ["done"]).then_some(())
    })
    .await;
}

/// The core was given the other account's numbers too long ago to go by them, so it asks once. Only
/// that account's questions count: a look at the agent's own account can fall between its stop and
/// its full window.
fn asked_long_ago(core: &Core, pair: &Pair, reset: i64) {
    under_lock(core, || {
        pair.second.reading_at(core, 20, reset, now() - 2 * MINUTE);
    });
}

/// The status line of the first agent's session replaces the numbers that the core was given, but
/// not the proof of the sign-in. Asked again, Claude Code would only repeat its answer and keep the
/// folder for half a minute.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_next_agent_moves_by_the_proof_that_the_first_one_got() {
    if !require_probe() {
        return;
    }
    let mut core = looks_often("");
    let vendor = with_readings(&mut core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
    let mut first = worker(&core, &mut owner, &pair, "first").await;
    let mut second = worker(&core, &mut owner, &pair, "second").await;
    let reset = in_an_hour();
    vendor.says(20, reset);
    asked_long_ago(&core, &pair, reset);
    let before = vendor.asked_of(&pair.second);
    play(&mut first, "menu_open", reset).await;
    let next = last_launch(&core);
    assert_resume(&next, &pair.second, &first.launch);
    first.peer = arrives(&core, &first, &next).await;
    let asked = vendor.asked_of(&pair.second);
    assert_eq!(asked, before + 1);

    first.terminal = json!({"id": first.terminal["id"], "generation": 2});
    first.launch = next;
    let window = json!({"used_percentage": 30, "resets_at": reset / 1_000});
    // Only a new answer of the service brings new numbers.
    let line = json!({"cost": {"total_api_duration_ms": 1_000},
        "rate_limits": {"five_hour": window, "seven_day": window}});
    status_line(&mut first, line).await;
    wait("the numbers of the session", || {
        let service = core.service();
        let handle = service.store_handle()?;
        let row = handle.lock().unwrap().account(&pair.second.id).unwrap()?;
        (row.account.limits?.source == LimitSource::ClaudeStatusline).then_some(())
    })
    .await;

    play(&mut second, "menu_open", reset).await;
    let next = last_launch(&core);
    assert_resume(&next, &pair.second, &second.launch);
    let _peer = arrives(&core, &second, &next).await;
    assert_eq!(vendor.asked_of(&pair.second), asked);
}

/// The proof runs out between the stop and the start, and the client has no answer any more. The
/// core goes by what it was told before the stop, so the agent neither waits nor goes back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_agent_waits_for_no_client() {
    if !require_probe() {
        return;
    }
    let mut core = looks_often("");
    let vendor = with_readings(&mut core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
    let mut role = worker(&core, &mut owner, &pair, "worker").await;
    let reset = in_an_hour();
    vendor.says(20, reset);
    asked_long_ago(&core, &pair, reset);
    let gate = (core.service().pty).park_restart_of(role.terminal["id"].as_str().unwrap());
    play(&mut role, "menu_open", reset).await;
    let parks = gate.clone();
    let stopped = tokio::task::spawn_blocking(move || parks.parks_within(BOUND)).await;
    let asked = vendor.asked_of(&pair.second);
    asked_long_ago(&core, &pair, reset);
    core.service().accounts.proofs.age(2 * MINUTE);
    *vendor.five_hour.lock().unwrap() = None;
    // Before anything can fail: the core cannot stop while the move is held.
    gate.open();
    assert!(stopped.unwrap(), "waiting for the stopped agent");

    let next = last_launch(&core);
    assert_resume(&next, &pair.second, &role.launch);
    let _peer = arrives(&core, &role, &next).await;
    assert_eq!(vendor.asked_of(&pair.second), asked);
}

/// The last worker has nothing against its move, and it reached its limit after all the others.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_stays_where_its_person_has_acted_or_nothing_proves_its_limit() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
    let mut roles = Vec::new();
    for key in ["esc", "row", "cancelled", "draft", "earlier", "moved"] {
        roles.push(worker(&core, &mut owner, &pair, key).await);
    }
    let [esc, row, cancelled, draft, earlier, moved] = roles.as_mut_slice() else {
        unreachable!("six workers");
    };
    let reset = in_an_hour();
    play(esc, "menu_closed_esc", reset).await;
    play(row, "menu_closed_row", reset).await;

    // Claude Code reports nothing when its wait is cancelled: only the key tells it.
    stops(&core, cancelled, "turn", |_| {}).await;
    presses(&core, cancelled, b"\x1b");
    shows_full(cancelled, "turn", reset).await;

    stops(&core, draft, "turn", |role| presses(&core, role, b"Fix")).await;
    shows_full(draft, "turn", reset).await;

    // The numbers of the turn before the stop can be older than it.
    shows_full(earlier, "turn", reset).await;
    stops(&core, earlier, "turn", |_| {}).await;

    play(moved, "menu_open", reset).await;
    let next = last_launch(&core);
    assert_resume(&next, &pair.second, &moved.launch);
    for role in [esc, row, cancelled, draft, earlier] {
        stays_where_it_is(&core, role);
        assert!(blocks(&core, role).is_empty(), "{}", role.id);
    }
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_is_moved_from_its_limit_only_while_the_project_moves_its_agents() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let accounts = [(&pair.first, None), (&pair.second, None)];
    let mut role = worker(&core, &mut owner, &pair, "worker").await;
    approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
    plan(&core, &pair.project, &accounts, &[], false);
    let reset = in_an_hour();
    play(&mut role, "menu_open", reset).await;
    tokio::time::sleep(LONG_ENOUGH).await;
    stays_where_it_is(&core, &role);
    assert_no_launch(&core);

    plan(&core, &pair.project, &accounts, &[], true);
    let next = last_launch(&core);
    assert_resume(&next, &pair.second, &role.launch);
    let _peer = arrives(&core, &role, &next).await;
    let shown = json!({"from_account_id": pair.first.id, "resets_at": timestamp(reset)});
    assert_eq!(shown_move(&mut owner, &pair, &role).await, shown);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn all_connected_subscriptions_applies_to_an_agent_already_working() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    plan(&core, &pair.project, &[(&pair.first, None)], &[], false);
    let mut role = worker(&core, &mut owner, &pair, "worker").await;
    let turn = "already-working";
    role.reports(
        "UserPromptSubmit",
        json!({"prompt_id":turn, "prompt":"Read the project"}),
    )
    .await;
    wait("the worker's current turn", || {
        (role.state(&core) == "running").then_some(())
    })
    .await;

    let features: Vec<_> = FEATURES
        .iter()
        .copied()
        .chain(["account_plan", "account_plan_all"])
        .collect();
    let mut editor = core.hello(core.owner_pid, None, &features).await.0;
    let query = json!({"project_id":pair.project});
    let current = editor.req("account.plan.get", query).await;
    let args = json!({
        "project_id":pair.project,
        "revision":ok(&current)["revision"],
        "claude_copy_accounts": [pair.first.id, pair.second.id],
        "plan":{"accounts":"all", "auto_move":true, "allowed":[], "overflow":[]},
    });
    ok(&editor.req("account.plan.set", args).await);
    assert_eq!(role.state(&core), "running");

    let reset = in_an_hour();
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":pair.second.id, "overage":"unknown"}),
        )
        .await);
    let query = json!({"project_id":pair.project, "role_id":role.id});
    pair.second.reading(&core, 10, reset);
    let preview = editor.req("account.plan.preview", query.clone()).await;
    assert_eq!(
        ok(&preview)["charge_check"],
        json!({"account_id":pair.second.id, "remaining_percent":90.0}),
        "{preview}"
    );
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":pair.second.id, "overage":"possible"}),
        )
        .await);
    let preview = editor.req("account.plan.preview", query.clone()).await;
    assert!(ok(&preview).get("charge_check").is_none(), "{preview}");
    assert!(ok(&preview)["next"].is_null(), "{preview}");
    assert!(
        ok(&preview)["skipped"]
            .as_array()
            .unwrap()
            .contains(&json!({
                "account_id": pair.second.id,
                "reason": "metered",
                "remaining_percent": 90.0
            })),
        "{preview}"
    );
    pair.second.reading(&core, 100, reset);
    let preview = editor.req("account.plan.preview", query.clone()).await;
    assert!(ok(&preview).get("charge_check").is_none(), "{preview}");
    assert!(ok(&preview)["next"].is_null(), "{preview}");
    assert!(
        ok(&preview)["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .all(|skipped| skipped.get("remaining_percent").is_none()),
        "{preview}"
    );
    pair.second.reading(&core, 10, reset);
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":pair.second.id, "overage":"none"}),
        )
        .await);
    let preview = editor.req("account.plan.preview", query).await;
    assert!(ok(&preview).get("charge_check").is_none(), "{preview}");
    assert_eq!(ok(&preview)["next"]["account_id"], pair.second.id);

    role.reports(
        "StopFailure",
        json!({"prompt_id":turn, "error":"rate_limit"}),
    )
    .await;
    wait("the same turn stops at its limit", || {
        (limit_stop(&core, &role)["prompt"] == turn).then_some(())
    })
    .await;
    shows_full(&mut role, turn, reset).await;
    let next = last_launch(&core);
    assert_resume(&next, &pair.second, &role.launch);
    let _peer = arrives(&core, &role, &next).await;
    let shown = json!({"from_account_id":pair.first.id, "resets_at":timestamp(reset)});
    assert_eq!(shown_move(&mut owner, &pair, &role).await, shown);
}

/// Their choice in the menu holds back only the core's own moves. What the agent does next they say.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_person_moves_an_agent_that_stands_at_its_limit_but_not_in_the_first_seconds() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let accounts = [(&pair.first, None), (&pair.second, None)];
    let mut role = worker(&core, &mut owner, &pair, "worker").await;
    plan(&core, &pair.project, &accounts, &[], false);
    play(&mut role, "menu_closed_row", in_an_hour()).await;
    wait("the full window", || {
        (!limit_stop(&core, &role)["read_at"].is_null()).then_some(())
    })
    .await;
    let id = role.terminal["id"].clone();
    let shown_at = |at: i64| {
        under_lock(&core, || {
            let changed = core.db().execute(
                "UPDATE generations SET launch = json_set(launch, '$.adapter.limit_stop.read_at', ?2)
                 WHERE terminal_id = ?1",
                params![id.as_str(), at],
            );
            assert_eq!(changed.unwrap(), 1);
        });
    };
    let args = json!({"terminal_id": id, "expect_generation": 1, "to_account_id": pair.second.id});

    shown_at(now() + MINUTE);
    let refused = owner
        .mutation("account.move", args.clone(), Uuid::now_v7())
        .await;
    let error = &refused["error"];
    assert_eq!(error["code"], "move_not_supported", "{refused}");
    assert_eq!(error["details"]["reason"], "limit_just_reached");
    stays_where_it_is(&core, &role);
    assert_no_launch(&core);

    shown_at(now() - MINUTE);
    let moved = owner.mutation("account.move", args, Uuid::now_v7()).await;
    assert_eq!(ok(&moved)["move"]["trigger"], "manual", "{moved}");
    let next = last_launch(&core);
    assert_resume(&next, &pair.second, &role.launch);
    assert_eq!(first_message(&next), None);
    let _peer = arrives(&core, &role, &next).await;
    // The person knows of their own move.
    assert!(shown_move(&mut owner, &pair, &role).await.is_null());
}

/// Claude Code goes on by itself then, or its person tells it to.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_that_comes_before_the_move_ends_it() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut role = worker(&core, &mut owner, &pair, "worker").await;
    stops(&core, &mut role, "turn", |_| {}).await;
    // Resets are whole seconds. At the beginning of one the next still lies ahead, and it comes
    // before the quiet is over.
    tokio::time::sleep(Duration::from_millis(
        1_000 - now().rem_euclid(1_000) as u64,
    ))
    .await;
    let reset = (now() / 1_000 + 1) * 1_000;
    shows_full(&mut role, "turn", reset).await;
    wait("the full window", || {
        (!limit_stop(&core, &role)["read_at"].is_null()).then_some(())
    })
    .await;
    tokio::time::sleep(LONG_ENOUGH).await;
    stays_where_it_is(&core, &role);
    assert!(blocks(&core, &role).is_empty());
    assert_no_launch(&core);
}

/// Its own wait goes on, so the agent is not stopped, and its person reads why once for a limit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_without_another_account_waits_on_and_its_limit_is_told_once() {
    for goes_on in [true, false] {
        let core = looks_often("");
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let mut role = worker(&core, &mut owner, &pair, "worker").await;
        pair.second.reading(&core, 100, in_an_hour());
        let reset = if goes_on {
            in_an_hour()
        } else {
            now() / 1_000 * 1_000 + 10_000
        };
        play(&mut role, "menu_open", reset).await;
        let full = (json!(pair.second.id), json!("reading_full"));
        assert_eq!(left_out(&core, &role).await, full);
        let notices = || traced(&core, "notifications.owner_move_blocked");
        wait("the person's notice", || (notices() == 1).then_some(())).await;

        stops(&core, &mut role, "letter", |_| {}).await;
        shows_full(&mut role, "letter", reset).await;
        tokio::time::sleep(LONG_ENOUGH).await;
        stays_where_it_is(&core, &role);
        assert_eq!(blocks(&core, &role).len(), 1);
        assert_eq!(notices(), 1);
        assert_eq!(traced(&core, "notifications.gate_stop"), 0);
        assert!(adapter(&core, &role.terminal).unwrap()["binding"]["gate_stop"].is_null());

        // The reason leaves the tab with the limit.
        if goes_on {
            role.reports("UserPromptSubmit", json!({"prompt": "Go on"}))
                .await;
            role.reports("Stop", json!({})).await;
        }
        wait("the end of the reason", || {
            (!blocks(&core, &role)[0].1).then_some(())
        })
        .await;
        assert!(terminal_generation(&core, &role.terminal, 1).is_some());
        assert_no_launch(&core);
    }
}

/// The work would begin anew there, and only after this agent is stopped. Its own client's account
/// takes the session, also behind the other one in the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_at_its_limit_is_not_stopped_for_an_account_of_another_client() {
    for room in [false, true] {
        let core = looks_often("");
        let codex = fake_codex(&core);
        // Codex could take the work: its pack has a place, as in a real project.
        let packs = pack_git(&core, true);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
        let other =
            Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
        other.catalogue(&["gpt-6.2-sol"]);
        other.reading(&core, 20, in_an_hour());
        let mut role = worker(&core, &mut owner, &pair, "worker").await;
        let accounts = [(&pair.first, None), (&other, None), (&pair.second, None)];
        plan(&core, &pair.project, &accounts, &[], true);
        if !room {
            pair.second.reading(&core, 100, in_an_hour());
        }
        play(&mut role, "menu_open", in_an_hour()).await;
        if room {
            assert_resume(&last_launch(&core), &pair.second, &role.launch);
        } else {
            let found = || Some(blocks(&core, &role).pop()?.0);
            let skipped = wait("the reason why nothing moved", found).await;
            let skipped: Vec<_> = skipped
                .as_array()
                .unwrap()
                .iter()
                .map(|skip| (skip["account_id"].clone(), skip["reason"].clone()))
                .collect();
            let left_out = [
                (json!(other.id), json!("unavailable")),
                (json!(pair.second.id), json!("reading_full")),
            ];
            assert_eq!(skipped, left_out);
            tokio::time::sleep(LONG_ENOUGH).await;
            stays_where_it_is(&core, &role);
            assert_no_launch(&core);
        }
        assert_eq!(packs.load(Ordering::Acquire), 0, "no handover was begun");
        assert!(codex.try_recv().is_err());
    }
}

/// The fixture's Claude, whose client can stay silent and whose agent can run a command.
#[derive(Default)]
struct ClaudeCode {
    silent: AtomicBool,
    /// The client in this folder stays silent whatever the others do.
    mute: Mutex<Option<PathBuf>>,
    /// The client names its plan, but the service gives it no numbers.
    without_numbers: AtomicBool,
    runs: AtomicBool,
    ran: AtomicBool,
}

impl ClaudeCode {
    fn install(core: &mut Core) -> Arc<Self> {
        let client = Arc::new(Self::default());
        let (send, launches) = mpsc::channel();
        core.launches = launches;
        let build = client.clone();
        core.machine.register_program(
            "build",
            Arc::new(move |ctx: ProcCtx, _| {
                build.ran.store(true, Ordering::Release);
                while build.runs.load(Ordering::Acquire) {
                    if !matches!(ctx.sleep(Duration::from_millis(20)), Ok(None)) {
                        return;
                    }
                }
                ctx.exit(0);
            }),
        );
        let double = client.clone();
        core.machine.register_program(
            core.root.path().canonicalize().unwrap().join("bin/claude"),
            Arc::new(move |ctx: ProcCtx, args| {
                let words: Vec<_> = args.iter().map(String::as_str).collect();
                match words.as_slice() {
                    ["--version"] => ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap(),
                    ["auth", "status"] | ["--safe-mode", "auth", "status"] => {
                        let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                        let status = json!({"authMethod": "claude.ai", "subscriptionType": "max",
                                            "configDirectory": home.map(PathBuf::from)});
                        ctx.write_out(status.to_string().as_bytes()).unwrap();
                    }
                    ["mcp", "serve"] => claude_answers::answer(&ctx),
                    ["--safe-mode", ..] => {
                        while double.silent.load(Ordering::Acquire) {
                            if !matches!(ctx.sleep(Duration::from_millis(20)), Ok(None)) {
                                return;
                            }
                        }
                        let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                        let home = home.map(PathBuf::from);
                        while home.is_some() && *double.mute.lock().unwrap() == home {
                            if !matches!(ctx.sleep(Duration::from_millis(20)), Ok(None)) {
                                return;
                            }
                        }
                        if double.without_numbers.load(Ordering::Acquire) {
                            return claude_answers::without_numbers(&ctx);
                        }
                        let limits = claude_answers::Limits {
                            given: now(),
                            five_hour: (20, in_an_hour()),
                            seven_day: None,
                        };
                        claude_answers::answer_with(&ctx, limits);
                    }
                    _ => {
                        let session = args
                            .windows(2)
                            .find(|arg| matches!(arg[0].as_str(), "--session-id" | "--resume"))
                            .unwrap()[1]
                            .clone();
                        let launch = Launch {
                            pid: ctx.pid(),
                            env: ctx.environment().clone(),
                            session,
                            args,
                            input_bytes: Default::default(),
                        };
                        send.send(launch).unwrap();
                        let mut builds = false;
                        loop {
                            if !builds && double.runs.load(Ordering::Acquire) {
                                builds = true;
                                ctx.spawn_child("build".into(), Vec::new(), false).unwrap();
                            }
                            match ctx.next_event(true, Duration::from_millis(20)) {
                                Ok(Event::Input(_) | Event::Tick | Event::Resize(_)) => {}
                                Ok(Event::Eof | Event::Signal(_)) | Err(_) => break,
                            }
                        }
                    }
                }
            }),
        );
        client
    }
}

/// The question comes with the choice when the numbers are old, and else with the check of the
/// chosen account. A session of its own there would not bring the agent's conversation along.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_whose_client_was_silent_takes_the_agent_once_it_answers() {
    if !require_probe() {
        return;
    }
    for age in [3 * MINUTE, 10 * MINUTE] {
        let mut core =
            looks_often("reading_min_interval_ms = 1\nvendor_command_timeout_ms = 3000\n");
        let client = ClaudeCode::install(&mut core);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
        let mut role = worker(&core, &mut owner, &pair, "worker").await;
        client.silent.store(true, Ordering::Release);
        pair.second.reading_at(&core, 20, in_an_hour(), now() - age);
        play(&mut role, "menu_open", in_an_hour()).await;
        let silent = (json!(pair.second.id), json!("reading_unknown"));
        assert_eq!(left_out(&core, &role).await, silent);
        stays_where_it_is(&core, &role);
        assert_no_launch(&core);

        client.silent.store(false, Ordering::Release);
        assert_resume(&last_launch(&core), &pair.second, &role.launch);
    }
}

/// The time of the account's stored numbers.
fn numbers_of(core: &Core, account: &Account) -> String {
    let read = "SELECT json_extract(reading, '$.read_at') FROM account_readings
                WHERE account_id = ?1";
    let db = core.db();
    db.query_row(read, [&account.id], |row| row.get(0)).unwrap()
}

/// The client gives its late answer while the try is held between its choice and its refusal.
/// Whatever comes of it, the gate opens, since the core cannot stop before.
#[track_caller]
fn answers_behind_the_choice(core: &Core, client: &ClaudeCode, account: &Account, gate: &Gate) {
    let held = gate.parks_within(BOUND);
    let old = numbers_of(core, account);
    client.silent.store(false, Ordering::Release);
    let until = Instant::now() + BOUND;
    while held && numbers_of(core, account) == old && Instant::now() < until {
        thread::sleep(Duration::from_millis(5));
    }
    let came = numbers_of(core, account) != old;
    gate.open();
    assert!(held, "the choice left no account out");
    assert!(came, "the late answer was not stored");
}

/// Event: the client gave no answer in time, and its answer came just after the choice had left the
/// account out. The answer ended the failure for which the account would have been asked again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_that_comes_right_after_the_choice_takes_the_agent_at_once() {
    if !require_probe() {
        return;
    }
    let mut core = looks_often("reading_min_interval_ms = 1\nvendor_command_timeout_ms = 3000\n");
    let client = ClaudeCode::install(&mut core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
    let mut role = worker(&core, &mut owner, &pair, "worker").await;
    client.silent.store(true, Ordering::Release);
    (pair.second).reading_at(&core, 20, in_an_hour(), now() - 10 * MINUTE);
    let terminal = role.terminal["id"].as_str().unwrap();
    let gate = core.service().pty.park_left_out_of(terminal);
    play(&mut role, "menu_open", in_an_hour()).await;
    answers_behind_the_choice(&core, &client, &pair.second, &gate);

    assert_resume(&last_launch(&core), &pair.second, &role.launch);
    let told = blocks(&core, &role);
    assert!(told.is_empty(), "told of a limit it has left: {told:?}");
}

/// Event: one more account answers just after the second choice of the same try. The try ends there,
/// and the account is asked again at the usual times.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_answer_right_after_the_second_choice_leaves_the_account_to_the_next_try() {
    if !require_probe() {
        return;
    }
    let mut core = looks_often("reading_min_interval_ms = 1\nvendor_command_timeout_ms = 3000\n");
    let client = ClaudeCode::install(&mut core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let claude = AccountClient::ClaudeCode;
    let third = Account::register(&core, &mut owner, "third", claude, false).await;
    let accounts = [(&pair.first, None), (&pair.second, None), (&third, None)];
    approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second, &third]);
    plan(&core, &pair.project, &accounts, &[], true);
    let mut role = worker(&core, &mut owner, &pair, "worker").await;
    client.silent.store(true, Ordering::Release);
    for account in [&pair.second, &third] {
        account.reading_at(&core, 20, in_an_hour(), now() - 10 * MINUTE);
    }
    let terminal = role.terminal["id"].as_str().unwrap().to_owned();
    let first = core.service().pty.park_left_out_of(&terminal);
    play(&mut role, "menu_open", in_an_hour()).await;
    let held = first.parks_within(BOUND);
    // The second account has answered by now, and is full.
    pair.second.reading(&core, 100, in_an_hour());
    let second = core.service().pty.park_left_out_of(&terminal);
    first.open();
    assert!(held, "the choice left no account out");
    answers_behind_the_choice(&core, &client, &third, &second);

    assert_resume(&last_launch(&core), &third, &role.launch);
}

/// Event: one account answers just after the choice while the client of another one still says
/// nothing. The agent does not wait for the silent one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_answer_right_after_the_choice_counts_beside_a_client_that_is_still_silent() {
    if !require_probe() {
        return;
    }
    let mut core = looks_often("reading_min_interval_ms = 1\nvendor_command_timeout_ms = 3000\n");
    let client = ClaudeCode::install(&mut core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let claude = AccountClient::ClaudeCode;
    let third = Account::register(&core, &mut owner, "third", claude, false).await;
    let accounts = [(&pair.first, None), (&pair.second, None), (&third, None)];
    approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second, &third]);
    plan(&core, &pair.project, &accounts, &[], true);
    let mut role = worker(&core, &mut owner, &pair, "worker").await;
    *client.mute.lock().unwrap() = Some(third.home.clone());
    client.silent.store(true, Ordering::Release);
    for account in [&pair.second, &third] {
        account.reading_at(&core, 20, in_an_hour(), now() - 10 * MINUTE);
    }
    let asked = json!({"account_id": third.id});
    ok(&owner.req("account.read_limits", asked).await);
    let terminal = role.terminal["id"].as_str().unwrap();
    let gate = core.service().pty.park_left_out_of(terminal);
    play(&mut role, "menu_open", in_an_hour()).await;
    answers_behind_the_choice(&core, &client, &pair.second, &gate);

    let next = last_launch(&core);
    *client.mute.lock().unwrap() = None;
    assert_resume(&next, &pair.second, &role.launch);
    let told = blocks(&core, &role);
    assert!(told.is_empty(), "waited for the silent client: {told:?}");
}

/// Event: the account's numbers lack the window that its share needs, and the service gives no
/// others. Its client has answered, so nothing is chosen or asked again for this stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn numbers_without_the_window_of_a_share_are_no_late_answer() {
    if !require_probe() {
        return;
    }
    let mut core = looks_often("reading_min_interval_ms = 1\nvendor_command_timeout_ms = 3000\n");
    let client = ClaudeCode::install(&mut core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let accounts = [(&pair.first, None), (&pair.second, Some(50))];
    plan(&core, &pair.project, &accounts, &[], true);
    let mut role = worker(&core, &mut owner, &pair, "worker").await;
    client.without_numbers.store(true, Ordering::Release);
    pair.second.reading(&core, 20, in_an_hour());
    let weekly = "UPDATE account_readings
                  SET reading = json_set(reading, '$.windows[0].name', 'seven_day',
                                         '$.windows[0].window_minutes', 10080)
                  WHERE account_id = ?1";
    let changed = core.db().execute(weekly, [&pair.second.id]);
    assert_eq!(changed.unwrap(), 1);
    let terminal = role.terminal["id"].as_str().unwrap().to_owned();
    let first = core.service().pty.park_left_out_of(&terminal);
    play(&mut role, "menu_open", in_an_hour()).await;
    let held = first.parks_within(BOUND);
    let next = core.service().pty.park_left_out_of(&terminal);
    first.open();
    assert!(held, "the choice left no account out");
    // Longer than the time of the first repeat, 3 s after the stop.
    let again = next.parks_within(Duration::from_secs(5));
    next.open();
    assert!(!again, "it chose again without a new answer");
    let unknown = (json!(pair.second.id), json!("reading_unknown"));
    assert_eq!(left_out(&core, &role).await, unknown);
    stays_where_it_is(&core, &role);
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_from_a_limit_waits_for_a_command_and_names_one_that_it_cut() {
    for ends in [true, false] {
        let bound = if ends {
            ""
        } else {
            "move_turn_wait_ms = 4000\n"
        };
        let mut core = looks_often(bound);
        let client = ClaudeCode::install(&mut core);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
        let mut role = worker(&core, &mut owner, &pair, "worker").await;
        stops(&core, &mut role, "turn", |_| {
            client.runs.store(true, Ordering::Release);
            wait_blocking("the command", || client.ran.load(Ordering::Acquire));
        })
        .await;
        shows_full(&mut role, "turn", in_an_hour()).await;
        if ends {
            tokio::time::sleep(LONG_ENOUGH).await;
            stays_where_it_is(&core, &role);
            assert_no_launch(&core);
            client.runs.store(false, Ordering::Release);
        }
        let next = last_launch(&core);
        // The command of the first session is no work of the next one.
        client.runs.store(false, Ordering::Release);
        assert_resume(&next, &pair.second, &role.launch);
        let told = told_to_go_on(&core, !ends);
        assert_eq!(first_message(&next), Some(told.as_str()), "ends: {ends}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worker_at_its_limit_tells_its_dispatcher_while_its_own_command_runs() {
    use crate::{
        agents::waits::OWN_MOVE_BOUND, ipc::control::tests::stop_reasons::Lead,
        wire::accounts::parse_limit_timestamp,
    };

    let mut core = looks_often("");
    let client = ClaudeCode::install(&mut core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
    let (lead_started, lead_launch) = core
        .launch(&mut owner, &pair.project, &pair.second.id, "lead", "lead")
        .await;
    let mut lead = Lead::of(&core, &pair.project, &lead_started, &lead_launch).await;
    let (started, launch) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let work = lead.gives(&started).await;
    let terminal = started["terminal"].clone();
    let peer = verified_claude(&core, &terminal, &launch, false).await;
    let mut role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };

    stops(&core, &mut role, "turn", |_| {
        client.runs.store(true, Ordering::Release);
        wait_blocking("the command", || client.ran.load(Ordering::Acquire));
    })
    .await;
    let reset = in_an_hour();
    shows_full(&mut role, "turn", reset).await;
    let since = wait("a dated limit prompt", || {
        let binding = &adapter(&core, &role.terminal)?["binding"];
        let date = binding["limit"]["resets_at"].as_str()?;
        let since = parse_limit_timestamp(binding["state_since"].as_str()?)?;
        (binding["state"] == "at_limit" && parse_limit_timestamp(date) == Some(reset))
            .then_some(since)
    })
    .await;

    // Let the prompt handler look at the live command. The notice clock advances separately.
    tokio::time::sleep(LONG_ENOUGH).await;
    let service = core.service();
    let terminal = role.terminal["id"].as_str().unwrap();
    assert!(service.pty.test_work_since(&service, terminal).is_some());
    stays_where_it_is(&core, &role);
    let due = since + OWN_MOVE_BOUND;
    service
        .pty
        .test_observe_task_turn(&service, terminal, due - 1);
    assert!(work.told(&core).is_empty());

    service.pty.test_observe_task_turn(&service, terminal, due);
    let told = work.told(&core);
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(work.ended(&core)["reason"], "at_limit", "{told:?}");
    assert!(service.pty.test_work_since(&service, terminal).is_some());
    stays_where_it_is(&core, &role);
    client.runs.store(false, Ordering::Release);
}

/// A command holds a ceiling for an hour at most (accounts.md 4.4).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_moved_at_a_ceiling_is_told_of_its_command_only_when_that_was_cut() {
    for runs in [true, false] {
        let core = looks_often("");
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
        let mut role = worker(&core, &mut owner, &pair, "worker").await;
        let mut tasks = vec![
            json!({"id": "b1", "type": "shell", "status": "running", "command": "gh run watch"}),
        ];
        tasks.retain(|_| runs);
        let push = json!({"prompt": "Push and wait for the checks"});
        role.reports("UserPromptSubmit", push).await;
        let end = json!({"background_tasks": tasks, "session_crons": []});
        role.reports("Stop", end).await;
        idle(&core, &mut role.peer, &role.terminal, &role.launch).await;
        under_lock(&core, || {
            let earlier = "UPDATE generations
                SET launch = json_set(launch, '$.adapter.turn.named.tasks[0].since', ?2)
                WHERE terminal_id = ?1 AND ?3";
            let since = now() - 60 * MINUTE;
            let id = role.terminal["id"].as_str();
            let changed = core.db().execute(earlier, params![id, since, runs]);
            assert_eq!(changed.unwrap(), usize::from(runs));
            let ceiling = "UPDATE accounts SET limit_ceiling_percent = 50 WHERE id = ?1";
            let changed = core.db().execute(ceiling, [&pair.first.id]);
            assert_eq!(changed.unwrap(), 1);
        });
        pair.first.reading(&core, 60, in_an_hour());
        check_gates(&core, &pair.project);
        let next = last_launch(&core);
        assert_resume(&next, &pair.second, &role.launch);
        let told = runs.then(|| told_to_go_on(&core, true));
        assert_eq!(first_message(&next), told.as_deref(), "{runs}");
    }
}

/// Install the client after launch so only a live check can see the target's first reply.
/// The next status reports the subscription and the client accepts the resumed session.
fn target_status(
    core: &mut Core,
    target: &Account,
    first: Option<&'static str>,
) -> Arc<AtomicUsize> {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let target_home = target.home.clone();
    let (send, launches) = mpsc::channel();
    core.launches = launches;
    core.machine.register_program(
        core.root.path().canonicalize().unwrap().join("bin/claude"),
        Arc::new(move |ctx: ProcCtx, args| {
            let words: Vec<_> = args.iter().map(String::as_str).collect();
            match words.as_slice() {
                ["--version"] => ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap(),
                ["auth", "status"] | ["--safe-mode", "auth", "status"] => {
                    let home = ctx
                        .environment()
                        .get(OsStr::new("CLAUDE_CONFIG_DIR"))
                        .unwrap();
                    let method = if home == target_home.as_os_str()
                        && counted.fetch_add(1, Ordering::SeqCst) == 0
                    {
                        first
                    } else {
                        Some("claude.ai")
                    };
                    let Some(method) = method else {
                        ctx.exit(1);
                        return;
                    };
                    let status = json!({"authMethod":method, "configDirectory":Path::new(home)});
                    ctx.write_out(status.to_string().as_bytes()).unwrap();
                }
                ["mcp", "serve"] => claude_answers::answer(&ctx),
                ["--safe-mode", ..] => claude_answers::numbers(&ctx),
                _ => {
                    let session =
                        args.windows(2).find(|pair| pair[0] == "--resume").unwrap()[1].clone();
                    send.send(Launch {
                        pid: ctx.pid(),
                        env: ctx.environment().clone(),
                        session,
                        args,
                        input_bytes: Default::default(),
                    })
                    .unwrap();
                    while let Ok(event) = ctx.next_event(true, BOUND) {
                        if matches!(event, Event::Eof | Event::Signal(_)) {
                            break;
                        }
                    }
                }
            }
        }),
    );
    calls
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unanswered_status_is_asked_again_before_an_automatic_move() {
    let mut core = looks_often("reading_min_interval_ms = 1\n");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
    let mut role = worker(&core, &mut owner, &pair, "worker").await;
    let calls = target_status(&mut core, &pair.second, None);
    play(&mut role, "menu_open", in_an_hour()).await;

    assert_eq!(
        left_out(&core, &role).await,
        (json!(pair.second.id), json!("reading_unknown"))
    );
    let next = last_launch(&core);
    assert!(
        calls.load(Ordering::SeqCst) >= 2,
        "the target must be asked again"
    );
    assert_resume(&next, &pair.second, &role.launch);
    let _peer = arrives(&core, &role, &next).await;
    assert_no_launch(&core);
}

/// Event: the other account is signed in with a token. adehq cannot tell whose subscription that is,
/// so nobody is moved there (docs/contracts/accounts.md 1.4).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_automatic_move_takes_nobody_to_an_account_with_a_token() {
    let mut core = looks_often("reading_min_interval_ms = 1\n");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut role = worker(&core, &mut owner, &pair, "worker").await;
    let calls = target_status(&mut core, &pair.second, Some("oauth_token"));
    play(&mut role, "menu_open", in_an_hour()).await;

    let left = (json!(pair.second.id), json!("billing_route_unknown"));
    assert_eq!(left_out(&core, &role).await, left);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    stays_where_it_is(&core, &role);
    assert_no_launch(&core);
}

async fn move_by_hand_with_status(first: Option<&'static str>) -> Value {
    let mut core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let mut role = worker(&core, &mut owner, &pair, "worker").await;
    let calls = target_status(&mut core, &pair.second, first);
    play(&mut role, "menu_closed_row", in_an_hour()).await;
    wait("the quiet at the limit", || {
        let read = limit_stop(&core, &role)["read_at"].as_i64()?;
        (now() - read >= LONG_ENOUGH.as_millis() as i64).then_some(())
    })
    .await;
    let args = json!({"terminal_id":role.terminal["id"], "expect_generation":1, "to_account_id":pair.second.id});
    let refused = owner.mutation("account.move", args, Uuid::now_v7()).await;
    assert_eq!(calls.load(Ordering::SeqCst), 1, "{refused}");
    stays_where_it_is(&core, &role);
    assert_no_launch(&core);
    refused["error"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_by_hand_reports_an_unanswered_status_as_reading_unknown() {
    let error = move_by_hand_with_status(None).await;
    assert_eq!(error["code"], "no_move_target", "{error}");
    assert_eq!(error["details"]["skipped"]["reason"], "reading_unknown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_by_hand_still_refuses_a_reported_api_key_as_metered() {
    let error = move_by_hand_with_status(Some("api_key")).await;
    assert_eq!(error["code"], "metered_target", "{error}");
}

struct MixedClientLimitScene {
    core: Core,
    _owner: Client,
    pair: Pair,
    codex: Account,
    codex_launches: mpsc::Receiver<Launch>,
    role: Role,
}

impl MixedClientLimitScene {
    /// A resumable Claude worker with neither a saved model nor a chosen client, in a real
    /// pack-capable project whose plan lists an eligible higher-ranked Codex account and an
    /// eligible Claude spare, stopped at its account's usage limit.
    async fn at_limit(legacy: bool) -> Self {
        use crate::{
            ipc::control::tests::account_plan::paid_sign_in::trust_hooks,
            store::account_plan::AccountPlanSource,
        };

        let core = looks_often("");
        let service = core.service();
        service.pty.test_park_periodic_gate_checks();
        service.pty.test_queue_turn_gates();
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        approve_claude_copy(&core, &pair.project, &[&pair.first, &pair.second]);
        pack_git(&core, true);

        let codex_launches = fake_codex(&core);
        let codex = Account::create_codex(&mut owner, "codex-spare").await;
        codex.catalogue(&["gpt-6.2-sol"]);
        trust_hooks(&core, &codex);
        let reset = in_an_hour();
        pair.first.reading(&core, 20, reset);
        pair.second.reading(&core, 20, reset);
        codex.reading(&core, 20, reset);
        plan(
            &core,
            &pair.project,
            &[(&pair.first, None), (&codex, None), (&pair.second, None)],
            &[],
            true,
        );

        let mut role = worker(&core, &mut owner, &pair, "worker").await;
        {
            let db = store(&core);
            let db = db.lock().unwrap();
            let role_row = db
                .role(role.id.as_str().unwrap())
                .unwrap()
                .expect("worker role exists");
            assert!(
                role_row.model.is_none(),
                "the fixture must leave the role without a saved model"
            );
            assert!(
                db.chosen_client(role.terminal["id"].as_str().unwrap())
                    .unwrap()
                    .is_none(),
                "the fixture must leave the choice of client to the plan"
            );
        }
        if legacy {
            under_lock(&core, || {
                let sql = "UPDATE project_account_settings SET plan_mode = 'legacy' WHERE project_id = ?1";
                assert_eq!(core.db().execute(sql, [&pair.project]).unwrap(), 1);
            });
        }
        {
            let db = store(&core);
            let db = db.lock().unwrap();
            let effective = db.effective_account_plan(&pair.project).unwrap();
            let expected = if legacy {
                AccountPlanSource::Legacy
            } else {
                AccountPlanSource::Project
            };
            assert_eq!(effective.source, expected);
            assert!(effective.plan.auto_move);
        }

        idle(&core, &mut role.peer, &role.terminal, &role.launch).await;
        assert!(
            codex_launches.try_recv().is_err(),
            "Codex started before the limit"
        );
        pair.first.reading(&core, 100, reset);
        check_gates(&core, &pair.project);

        Self {
            core,
            _owner: owner,
            pair,
            codex,
            codex_launches,
            role,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_legacy_plan_moves_a_role_without_a_model_only_within_its_client() {
    let scene = MixedClientLimitScene::at_limit(true).await;
    let role_id = scene.role.id.as_str().unwrap();
    let terminal_id = scene.role.terminal["id"].as_str().unwrap();
    let next = wait("ADE-1251: Claude resume on spare under legacy plan", || {
        if let Ok(other) = scene.codex_launches.try_recv() {
            let handovers = store(&scene.core)
                .lock()
                .unwrap()
                .handovers_of(role_id)
                .unwrap();
            panic!(
                "ADE-1251: legacy plan launched Codex instead of resuming on Claude spare {}; \
                 codex_home={:?}, args={:?}, handovers={:?}",
                scene.pair.second.id,
                other.env.get(OsStr::new("CODEX_HOME")),
                other.args,
                handovers,
            );
        }
        scene.core.launches.try_recv().ok()
    })
    .await;

    assert_resume(&next, &scene.pair.second, &scene.role.launch);
    let _peer = arrives(&scene.core, &scene.role, &next).await;
    let moves = store(&scene.core)
        .lock()
        .unwrap()
        .moves_of(terminal_id)
        .unwrap();
    assert_eq!(moves.len(), 1, "{moves:?}");
    assert_eq!(moves[0].from_account_id, scene.pair.first.id);
    assert_eq!(moves[0].to_account_id, scene.pair.second.id);
    assert_eq!(moves[0].vendor_session_id, scene.role.launch.session);
    assert!(
        store(&scene.core)
            .lock()
            .unwrap()
            .handovers_of(role_id)
            .unwrap()
            .is_empty(),
        "legacy plan must not start a cross-client handover"
    );
    assert!(
        scene.codex_launches.try_recv().is_err(),
        "legacy plan must not launch Codex"
    );
    assert_no_launch(&scene.core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_managed_plan_moves_a_role_without_a_model_to_another_client() {
    use crate::wire::agents::{AdapterHandoverKind, AdapterHandoverPhase};

    let scene = MixedClientLimitScene::at_limit(false).await;
    let role_id = scene.role.id.as_str().unwrap();
    let next = scene
        .codex_launches
        .recv_timeout(BOUND)
        .expect("ADE-1251 guard: managed plan must launch the higher-ranked Codex account");
    assert_eq!(
        next.env.get(OsStr::new("CODEX_HOME")),
        Some(scene.codex.home.as_os_str())
    );
    assert_model(&next, "gpt-6.2-sol");
    assert_ne!(next.session, scene.role.launch.session);
    assert!(
        next.args
            .iter()
            .all(|arg| arg != "resume" && arg != "--resume")
    );
    let tab = json!({"id": scene.role.terminal["id"], "generation": 2});
    prove_codex(&scene.core, &tab, &next, false).await;
    let history = wait(
        "ADE-1251 guard: one verified cross-client handover under managed plan",
        || {
            let rows = store(&scene.core)
                .lock()
                .unwrap()
                .handovers_of(role_id)
                .unwrap();
            matches!(rows.as_slice(), [row] if row.phase == AdapterHandoverPhase::Done)
                .then_some(rows)
        },
    )
    .await;
    let moved = &history[0];
    assert_eq!(moved.kind, AdapterHandoverKind::OtherClient);
    assert_eq!(moved.from_generation, 1);
    assert_eq!(moved.to_generation, Some(2));
    assert_eq!(
        moved.request.to.account_id.as_deref(),
        Some(scene.codex.id.as_str())
    );
    assert!(moved.pack_kept);
    assert!(move_states(&scene.core, &scene.role.terminal).is_empty());
    assert_no_launch(&scene.core);
    assert!(
        scene.codex_launches.try_recv().is_err(),
        "Codex started twice"
    );
}
