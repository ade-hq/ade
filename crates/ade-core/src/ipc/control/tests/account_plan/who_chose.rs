//! What a role's preview says of the agent that runs now (pick.md, "Who chose the account of a
//! running agent"): who chose its account, and the last switch while that still explains it.
use super::{
    choice::{Working, choose},
    *,
};

const HOUR: i64 = 3_600_000;
pub(super) const QUICK_RECOVERY: &str =
    "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n";

/// The answer the agent's tab gets, in a window that pressed nothing.
pub(super) async fn shown(core: &Core, pair: &Pair, started: &Value) -> Value {
    let mut window = directory_test_picker(core).await;
    let args = json!({"project_id":pair.project, "role_id":started["role"]["id"]});
    ok(&window.req("account.plan.preview", args).await).clone()
}

/// `by`: who chose the account, or `None` when the answer says nothing of it.
fn assert_active(shown: &Value, account: &Account, by: Option<&str>) {
    let mut expected = json!({"account_id":account.id, "client":account.client});
    if let Some(by) = by {
        expected["chosen_by"] = json!(by);
    }
    assert_eq!(shown["active"], expected, "{shown}");
}

fn assert_switch(shown: &Value, done: bool, from: &Account, to: &Account) {
    let outcome = &shown["outcome"];
    assert_eq!(outcome["done"], done, "{shown}");
    assert_eq!(outcome["from_account_id"], from.id, "{shown}");
    assert_eq!(outcome["to_account_id"], to.id, "{shown}");
}

/// The session of the role's launch `generation` is proven.
pub(super) async fn verified(
    core: &Core,
    role: &Working,
    generation: u64,
    resume: bool,
) -> (Launch, Client) {
    let launch = last_launch(core);
    let current = json!({"id":role.terminal()["id"], "generation":generation});
    let peer = verified_claude(core, &current, &launch, resume).await;
    (launch, peer)
}

/// A role whose session comes back on its own account after the machine restarted. `named`: the
/// person named the second account at the start, else the plan chose the first one.
async fn back_after_a_restart(named: bool) {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        QUICK_RECOVERY,
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (account, by) = if named {
        (&pair.second, "person")
    } else {
        (&pair.first, "plan")
    };
    let given = named.then_some(account);
    let role = Working::start(&core, &mut owner, &pair.project, given, account).await;
    let answer = shown(&core, &pair, &role.started).await;
    assert_active(&answer, account, Some(by));
    assert!(answer["outcome"].is_null(), "{answer}");

    reboot_policy(&mut owner, &role.started).await;
    let Working {
        started,
        launch,
        peer,
    } = role;
    drop((peer, owner));
    core.restart();
    let resumed = last_launch(&core);
    assert_resume(&resumed, account, &launch);
    let current = json!({"id":started["terminal"]["id"], "generation":2});
    let _proof = verified_claude(&core, &current, &resumed, true).await;
    let mut owner = core.owner().await;
    wait_recovery(&mut owner, &pair.project, &started, "recovered").await;
    let answer = shown(&core, &pair, &started).await;
    assert_active(&answer, account, Some(by));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_named_at_the_start_is_the_persons_also_after_a_restart() {
    back_after_a_restart(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_of_the_plan_is_the_plans_also_after_a_restart() {
    back_after_a_restart(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_chosen_earlier_is_the_persons_once_the_role_runs_on_it() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    choose(&core, &role.started["role"]["id"], &pair.second);
    // The choice waits for the next launch, and the agent still runs where the plan put it.
    let answer = shown(&core, &pair, &role.started).await;
    assert_active(&answer, &pair.first, Some("plan"));

    let response = role.relaunch(&mut owner, 1, json!({})).await;
    assert_account(ok(&response), &pair.second);
    let _current = verified(&core, &role, 2, false).await;
    let answer = shown(&core, &pair, &role.started).await;
    assert_active(&answer, &pair.second, Some("person"));
}

/// Event: the PM restarts a worker on another account than the person chose for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_that_another_role_named_is_nobodys_choice() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (first, second) = (&pair.first, &pair.second);
    let (_, process) = core
        .launch(&mut owner, &pair.project, &first.id, "pm", "pm")
        .await;
    let (mut pm, _) = core.capability(&process).await;
    let role = Working::start(&core, &mut owner, &pair.project, Some(second), second).await;

    let named = json!({"account_id":first.id});
    ok(&role.relaunch(&mut pm, 1, named).await);
    let _current = verified(&core, &role, 2, false).await;
    let answer = shown(&core, &pair, &role.started).await;
    assert_active(&answer, first, None);

    // The person's choice was left alone: their next press goes back to it and says so.
    ok(&role.relaunch(&mut owner, 2, json!({})).await);
    let _current = verified(&core, &role, 3, false).await;
    let answer = shown(&core, &pair, &role.started).await;
    assert_active(&answer, second, Some("person"));
}

/// The role stands at its limit prompt, where a person can move it, and nothing moves it itself.
async fn at_its_limit(core: &Core, owner: &mut Client, pair: &Pair) -> Working {
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(core, &pair.project, &accounts, &[], false);
    let mut role = Working::start(core, owner, &pair.project, None, &pair.first).await;
    let terminal = role.started["terminal"].clone();
    let failure = json!({"hook_event_name":"StopFailure", "error":"rate_limit",
        "session_id":role.launch.session});
    hook(&mut role.peer, &terminal, "StopFailure", failure).await;
    wait("the rate-limit failure", || {
        (adapter(core, &terminal)?["binding"]["state"] == "at_limit").then_some(())
    })
    .await;
    let window = json!({"used_percentage":100, "resets_at":(now() + HOUR) / 1000});
    let payload = json!({"session_id":role.launch.session, "rate_limits":{"five_hour":window}});
    let line = json!({"t":"ntf","op":"adapter.report","args":{
        "terminal_id":terminal["id"], "generation":terminal["generation"],
        "source":"claude_statusline", "event":null, "payload":payload,
        "truncated":false, "payload_bytes":payload.to_string().len(),
    }});
    role.peer.send(&line).await;
    wait("the full window", || {
        (adapter(core, &terminal)?["binding"]["limit"]["kind"] == "usage_limit").then_some(())
    })
    .await;
    idle(core, &mut role.peer, &terminal, &role.launch).await;
    role
}

async fn move_by_hand(owner: &mut Client, role: &Working, to: &Account) {
    let args = json!({"terminal_id":role.terminal()["id"], "expect_generation":1,
        "to_account_id":to.id});
    let response = owner.mutation("account.move", args, Uuid::now_v7()).await;
    assert_eq!(ok(&response)["move"]["trigger"], "manual", "{response}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_finished_move_by_hand_is_the_persons_choice_in_every_window() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let role = at_its_limit(&core, &mut owner, &pair).await;
    let answer = shown(&core, &pair, &role.started).await;
    assert_active(&answer, &pair.first, Some("plan"));

    move_by_hand(&mut owner, &role, &pair.second).await;
    let (moved, _proof) = verified(&core, &role, 2, true).await;
    assert_resume(&moved, &pair.second, &role.launch);
    wait("the move to settle", || {
        (move_states(&core, role.terminal()) == ["done"]).then_some(())
    })
    .await;
    let answer = shown(&core, &pair, &role.started).await;
    assert_active(&answer, &pair.second, Some("person"));
    assert_switch(&answer, true, &pair.first, &pair.second);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_that_goes_back_is_told_until_the_next_launch() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let role = at_its_limit(&core, &mut owner, &pair).await;
    move_by_hand(&mut owner, &role, &pair.second).await;
    let target = last_launch(&core);
    assert_resume(&target, &pair.second, &role.launch);
    // The client goes on in the file of the account it left, so the move is not proven.
    let current = json!({"terminal":{"id":role.terminal()["id"], "generation":2}});
    let mut proof = report(&current, &target.session, &transcript(&role.launch));
    proof["args"]["payload"]["source"] = json!("resume");
    proof["args"]["payload_bytes"] = json!(proof["args"]["payload"].to_string().len());
    let (mut peer, _) = core.hello(target.pid, None, FEATURES).await;
    peer.send(&proof).await;
    let (back, _proof) = verified(&core, &role, 3, true).await;
    assert_resume(&back, &pair.first, &role.launch);
    wait("the move to settle", || {
        (move_states(&core, role.terminal()) == ["failed"]).then_some(())
    })
    .await;
    // The launch elsewhere ended the stay that the plan had begun.
    let answer = shown(&core, &pair, &role.started).await;
    assert_active(&answer, &pair.first, None);
    assert_switch(&answer, false, &pair.first, &pair.second);
    assert_eq!(answer["outcome"]["failure"], "rolled_back", "{answer}");

    pair.first.reading(&core, 20, now() + HOUR);
    let named = json!({"account_id":pair.first.id});
    ok(&role.relaunch(&mut owner, 3, named).await);
    let _current = verified(&core, &role, 4, false).await;
    let answer = shown(&core, &pair, &role.started).await;
    assert_active(&answer, &pair.first, Some("person"));
    assert!(answer["outcome"].is_null(), "{answer}");
}

/// Event: the plan moved the agent to an account, somebody took it elsewhere and back. The move
/// and the plan's decision for it are of the earlier stay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_back_on_an_account_shows_no_decision_and_no_switch_of_its_earlier_stay() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (first, second) = (&pair.first, &pair.second);
    let third =
        Account::register(&core, &mut owner, "third", AccountClient::ClaudeCode, false).await;
    third.reading(&core, 20, now() + HOUR);
    let accounts = [(first, None), (second, None), (&third, None)];
    plan(&core, &pair.project, &accounts, &[], true);
    let (_, process) = core
        .launch(&mut owner, &pair.project, &third.id, "pm", "pm")
        .await;
    let (mut pm, _) = core.capability(&process).await;
    let role = Working::start(&core, &mut owner, &pair.project, None, first).await;
    first.reading(&core, 100, now() + HOUR);
    check_gates(&core, &pair.project);
    let (moved, _proof) = verified(&core, &role, 2, true).await;
    assert_resume(&moved, second, &role.launch);
    wait("the move to settle", || {
        (move_states(&core, role.terminal()) == ["done"]).then_some(())
    })
    .await;
    let answer = shown(&core, &pair, &role.started).await;
    assert_active(&answer, second, Some("plan"));
    assert_switch(&answer, true, first, second);

    for (generation, account) in [(2, &third), (3, second)] {
        let named = json!({"account_id":account.id});
        ok(&role.relaunch(&mut pm, generation, named).await);
        let _current = verified(&core, &role, generation + 1, false).await;
        let answer = shown(&core, &pair, &role.started).await;
        assert_active(&answer, account, None);
        assert!(answer["outcome"].is_null(), "{answer}");
    }
}

/// Event: a move fails, and somebody has signed the account that the agent left in with a key
/// outside adehq since. The agent does not return on that key, nor while the client does not say
/// who is signed in: it stays stopped, and the move says why. With the plan it returns, but not on a
/// key put in while that start waited behind its locks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_move_returns_no_agent_on_a_key_that_only_the_client_knows() {
    for (method, reason, waits, asks) in [
        ("api_key", Some("paid_key"), vec![], 1),
        ("silent", Some("sign_in_unknown"), vec![], 1),
        ("claude.ai", None, vec![], 1),
        // At the question, at the spawn, and at the question of the second try.
        (
            "claude.ai>api_key",
            Some("paid_key"),
            vec![0, 10_000, 10_000],
            2,
        ),
    ] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        // The settings of an organisation: adehq never asks there for the limits.
        fs::write(pair.first.home.join("remote-settings.json"), "{}").unwrap();
        let role = at_its_limit(&core, &mut owner, &pair).await;
        move_by_hand(&mut owner, &role, &pair.second).await;
        let target = last_launch(&core);
        assert_resume(&target, &pair.second, &role.launch);
        fs::write(pair.first.home.join("auth-method"), method).unwrap();
        let asked = pair.first.home.join("asked");
        fs::write(&asked, "").unwrap();
        let later = waits.into_iter().map(|ms| (pair.first.id.clone(), ms));
        crate::supervisor::duty::LATER.lock().unwrap().extend(later);
        // The client goes on in the file of the account it left, so the move is not proven.
        let current = json!({"terminal":{"id":role.terminal()["id"], "generation":2}});
        let mut proof = report(&current, &target.session, &transcript(&role.launch));
        proof["args"]["payload"]["source"] = json!("resume");
        proof["args"]["payload_bytes"] = json!(proof["args"]["payload"].to_string().len());
        let (mut peer, _) = core.hello(target.pid, None, FEATURES).await;
        peer.send(&proof).await;
        if reason.is_none() {
            let (back, _proof) = verified(&core, &role, 3, true).await;
            assert_resume(&back, &pair.first, &role.launch);
        }
        // A start on the key would wait for its proof, so either one ends the wait.
        let back = || terminal_generation(&core, role.terminal(), 3).is_some();
        wait("the end of the move or a start", || {
            (reason.is_some() && back() || move_states(&core, role.terminal()) == ["failed"])
                .then_some(())
        })
        .await;
        let started = usize::from(back());
        let questions = fs::read(&asked).unwrap().len();
        eprintln!("ran: a failed move, {method}: {started} started, asked {questions}");
        assert_eq!(started, usize::from(reason.is_none()), "{method}");
        let (outcome, failure): (String, String) = core
            .db()
            .query_row("SELECT outcome, failure FROM account_moves", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        let failure: Value = serde_json::from_str(&failure).unwrap();
        eprintln!(
            "ran: a failed move, the client says {method}: {started} started, asked {questions}, \
             {outcome}, {failure}"
        );
        let ended = if reason.is_some() {
            "old_lost"
        } else {
            "rolled_back"
        };
        assert_eq!(outcome, ended, "{method}");
        assert_eq!(
            failure["details"]["old_account"],
            json!(reason),
            "{failure}"
        );
        assert_eq!(questions, asks, "{method}");
        assert_no_launch(&core);
    }
}
