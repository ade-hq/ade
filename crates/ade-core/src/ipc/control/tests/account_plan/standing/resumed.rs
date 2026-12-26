//! A session that stood at its limit and was resumed without a word still stands there, also after a
//! restart of the core and when the reset fell into a time without one (docs/contracts/recovery.md, a
//! role that stands at its limit).
use super::*;

/// The client's status line shows its five-hour window as used up.
pub(super) async fn used_up(core: &Core, role: &mut Role, resets_at: i64) {
    let shown = json!({"session_id": role.launch.session, "prompt_id": "fixture-limit",
        "rate_limits": {"five_hour": {"used_percentage": 100, "resets_at": resets_at / 1000}}});
    let status = json!({"t": "ntf", "op": "adapter.report", "args": {
        "terminal_id": role.terminal["id"], "generation": role.terminal["generation"],
        "source": "claude_statusline", "event": null, "payload": shown, "truncated": false,
        "payload_bytes": shown.to_string().len()}});
    role.peer.send(&status).await;
    wait("the limit with its date", || {
        let limit = &adapter(core, &role.terminal)?["binding"]["limit"];
        (limit["kind"] == "usage_limit").then_some(())
    })
    .await;
}

/// A role at a limit with a date. No check of the account stops it there.
async fn stands(core: &Core, owner: &mut Client, pair: &Pair, key: &str) -> Role {
    core.service().pty.test_queue_turn_gates();
    let mut role = Role::limited(core, owner, pair, key).await;
    used_up(core, &mut role, now() + 60 * MINUTE).await;
    role
}

/// Moves the stored times of the ended first generation instead of waiting: it came to the limit two
/// hours ago, and the reset was half an hour ago.
fn long_ago(core: &Core, role: &Role) -> (i64, i64) {
    let (since, reset) = (now() - 120 * MINUTE, now() - 30 * MINUTE);
    under_lock(core, || {
        let db = core.db();
        let terminal = role.terminal["id"].as_str();
        let ended = "UPDATE generations SET launch = json_set(launch, '$.adapter.turn.end.at', ?2)
                     WHERE terminal_id = ?1 AND n = 1";
        assert_eq!(db.execute(ended, params![terminal, since]).unwrap(), 1);
        let marked = "UPDATE recovery_marks SET resets_at = ?2
                      WHERE terminal_id = ?1 AND generation = 1 AND at_limit = 1";
        assert_eq!(db.execute(marked, params![terminal, reset]).unwrap(), 1);
    });
    (since, reset)
}

/// How many marks say that the first generation ended at a limit.
fn marks_at_a_limit(core: &Core, role: &Role) -> i64 {
    let marks = "SELECT count(*) FROM recovery_marks
                 WHERE terminal_id = ?1 AND generation = 1 AND at_limit = 1";
    let terminal = role.terminal["id"].as_str();
    core.db()
        .query_row(marks, [terminal], |row| row.get(0))
        .unwrap()
}

/// Leaves the ended first generation as an older build did, which kept the limit after the agent had
/// gone on: marked at that limit, whose reset was half an hour ago.
fn marked_by_an_older_build(core: &Core, role: &Role) {
    let (since, reset) = (now() - 120 * MINUTE, now() - 30 * MINUTE);
    let limit = json!({"kind": "usage_limit", "resets_at": timestamp(reset),
        "source": "forwarder"});
    under_lock(core, || {
        let db = core.db();
        let terminal = role.terminal["id"].as_str();
        let kept = "UPDATE generations SET launch = json_set(launch,
                        '$.adapter.turn.end.at', ?2, '$.adapter.binding.limit', json(?3))
                    WHERE terminal_id = ?1 AND n = 1";
        let kept = db.execute(kept, params![terminal, since, limit.to_string()]);
        assert_eq!(kept.unwrap(), 1);
        let marked = "INSERT INTO recovery_marks
                          (terminal_id, generation, at_limit, resets_at, recorded_at)
                      VALUES (?1, 1, 1, ?2, ?3)
                      ON CONFLICT (terminal_id, generation) DO UPDATE
                      SET at_limit = 1, resets_at = excluded.resets_at";
        let marked = db.execute(marked, params![terminal, reset, now()]);
        assert_eq!(marked.unwrap(), 1);
    });
}

/// The person starts the session again, with these arguments beside the usual ones. The vendor has
/// just said that the account has room: nobody starts an agent where the limit is unknown
/// (docs/contracts/accounts.md 4.4).
pub(super) async fn resumed(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    role: Role,
    more: Value,
) -> Role {
    five_hour(core, &pair.first, (2, now() + 300 * MINUTE), now());
    let mut args = json!({"role_id": role.id, "expect_generation": role.terminal["generation"],
        "session": "resume", "grace_ms": 0});
    args.as_object_mut()
        .unwrap()
        .extend(more.as_object().unwrap().clone());
    let answer = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    let terminal = ok(&answer)["terminal"].clone();
    let launch = last_launch(core);
    assert_eq!(launch.session, role.launch.session);
    let peer = verified_claude(core, &terminal, &launch, true).await;
    Role {
        terminal,
        launch,
        peer,
        ..role
    }
}

/// The same on the other account. That is a move, which answers only after the new session has
/// reported, so the client reports while the request is open.
async fn resumed_on_the_other_account(core: &Core, pair: &Pair, role: Role) -> Role {
    let generation = role.terminal["generation"].as_u64().unwrap();
    let args = json!({"role_id": role.id, "expect_generation": generation,
        "session": "resume", "grace_ms": 0, "account_id": pair.second.id});
    let mut person = core.owner().await;
    let pressed = tokio::spawn(async move {
        person
            .mutation("agent.relaunch", args, Uuid::now_v7())
            .await
    });
    let Ok(launch) = core.launches.recv_timeout(BOUND) else {
        panic!("nothing was started: {:?}", pressed.await);
    };
    assert_resume(&launch, &pair.second, &role.launch);
    let terminal = json!({"id": role.terminal["id"], "generation": generation + 1});
    let peer = verified_claude(core, &terminal, &launch, true).await;
    ok(&pressed.await.unwrap());
    Role {
        terminal,
        launch,
        peer,
        ..role
    }
}

pub(super) async fn stopped(owner: &mut Client, role: &Role) {
    let args = json!({"role_id": role.id, "expect_generation": role.terminal["generation"],
        "grace_ms": 0});
    let answer = owner.mutation("agent.stop", args, Uuid::now_v7()).await;
    assert_eq!(ok(&answer)["terminal"]["state"], "exited", "{answer}");
}

/// One proof more than `proved`, and the minute after it.
pub(super) async fn is_proved(core: &Core, proved: usize) {
    wait("the proof", || {
        (traced(core, PROVED) > proved).then_some(())
    })
    .await;
    core.service().pty.age_reset_proofs(MINUTE);
}

/// Event: the agent stops at its limit, adehq restarts, the reset comes while nothing runs, and the
/// person opens the session again. A second restart changes nothing, and any turn ends it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_resumed_after_its_reset_waits_as_one_that_did_not_go_on() {
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let mut role = stands(&core, &mut owner, &pair, "worker").await;
    let mut since = None;
    for generation in [2, 3] {
        core.restart();
        owner = core.owner().await;
        if since.is_none() {
            since = Some(long_ago(&core, &role));
        }
        let proved = traced(&core, PROVED);
        role = resumed(&core, &mut owner, &pair, role, json!({})).await;
        assert_eq!(role.terminal["generation"], generation);
        assert_eq!(role.state(&core), "at_limit");
        is_proved(&core, proved).await;
        let wait = waits_for(&mut owner, &pair, &role, "limit_reset").await;
        let (since, reset) = since.unwrap();
        // One limit is one wait, so nobody is told of it twice.
        assert_eq!(wait["id"], format!("limit_reset:1:{since}"), "{wait}");
        assert_eq!(wait["since"], timestamp(since), "{wait}");
        assert_eq!(awaited(&core, &role), Some((reset, true)));
        assert_no_launch(&core);
    }
    role.reports("UserPromptSubmit", json!({"prompt": "Go on"}))
        .await;
    wait("the turn", || {
        (role.state(&core) == "running").then_some(())
    })
    .await;
    assert_eq!(waits(&mut owner, &pair, &role).await, Value::Null);
    role.reports("Stop", json!({"background_tasks": []})).await;
    wait("the end of the turn", || {
        (role.state(&core) == "waiting_input").then_some(())
    })
    .await;
    two_looks(&core).await;
    assert_eq!(waits(&mut owner, &pair, &role).await, Value::Null);
}

/// Event: a person's own agent has no task, so only its state says that it stands. It stopped at its
/// limit, adehq restarted, and the person opened the session after the reset. The client reports that
/// nobody types there. A page calls an agent free when its state is `waiting_input`, and this one's
/// never is; `ui/e2e/stop-reasons.spec.ts` shows what the pages say of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_without_a_task_that_is_resumed_after_its_reset_is_never_free() {
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let role = stands(&core, &mut owner, &pair, "worker").await;
    core.restart();
    owner = core.owner().await;
    long_ago(&core, &role);
    let proved = traced(&core, PROVED);
    let mut role = resumed(&core, &mut owner, &pair, role, json!({})).await;
    idle(&core, &mut role.peer, &role.terminal, &role.launch).await;
    two_looks(&core).await;
    assert_eq!(listed_state(&mut owner, &pair, &role).await, "at_limit");
    is_proved(&core, proved).await;
    waits_for(&mut owner, &pair, &role, "limit_reset").await;
    idle(&core, &mut role.peer, &role.terminal, &role.launch).await;
    two_looks(&core).await;
    assert_eq!(listed_state(&mut owner, &pair, &role).await, "at_limit");
    let wait = waits(&mut owner, &pair, &role).await;
    assert_eq!(wait["reason"], "limit_reset", "{wait}");
}

/// The state of the agent as the windows get it.
async fn listed_state(owner: &mut Client, pair: &Pair, role: &Role) -> Value {
    let project = json!({"project_id": pair.project});
    let listed = owner.req("terminal.list", project).await;
    let tabs = ok(&listed)["terminals"].as_array().unwrap();
    let tab = tabs.iter().find(|tab| tab["id"] == role.terminal["id"]);
    tab.unwrap()["agent"]["state"].clone()
}

/// The same button as for an agent that was never stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_person_makes_a_session_resumed_after_its_reset_go_on() {
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let role = stands(&core, &mut owner, &pair, "worker").await;
    core.restart();
    owner = core.owner().await;
    let (_, reset) = long_ago(&core, &role);
    let proved = traced(&core, PROVED);
    let role = resumed(&core, &mut owner, &pair, role, json!({})).await;
    is_proved(&core, proved).await;
    let wait = waits_for(&mut owner, &pair, &role, "limit_reset").await;
    let pressed = owner
        .mutation("agent.relaunch", go_on(&role, &wait["id"]), Uuid::now_v7())
        .await;
    assert_eq!(ok(&pressed)["terminal"]["generation"], 3, "{pressed}");
    let launch = last_launch(&core);
    assert_eq!(launch.session, role.launch.session);
    let line = launch.args.iter().any(|arg| arg.starts_with("adehq: "));
    assert!(line, "{:?}", launch.args);
    let sent = lines(&core, &role);
    assert_eq!((sent[0].0.as_str(), sent[0].1), ("sent", Some(reset)));
}

/// adehq restarts an agent that ended with adehq itself, once the person allows that. What a person
/// stopped it only shows, whatever ended the agent after that (recovery.md, qualifying stops).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn adehq_makes_a_resumed_session_go_on_only_when_no_person_had_stopped_it() {
    for by_person in [false, true] {
        let (mut core, _vendor, mut owner, pair) = fixture().await;
        let mut role = stands(&core, &mut owner, &pair, "worker").await;
        if by_person {
            stopped(&mut owner, &role).await;
        } else {
            core.restart();
            owner = core.owner().await;
        }
        let (_, reset) = long_ago(&core, &role);
        if by_person {
            // The person's stop is remembered through an end that was not theirs.
            role = resumed(&core, &mut owner, &pair, role, json!({})).await;
            core.restart();
            owner = core.owner().await;
        }
        let proved = traced(&core, PROVED);
        role = resumed(&core, &mut owner, &pair, role, json!({})).await;
        allow(&mut owner, &role, "ade", &["reset"], 0).await;
        is_proved(&core, proved).await;
        if !by_person {
            wait("the restart by adehq", || {
                (traced(&core, "recovery.standing_restart") > 0).then_some(())
            })
            .await;
            super::restart::restarted(&core, role, reset).await;
            continue;
        }
        let wait = waits_for(&mut owner, &pair, &role, "limit_reset").await;
        assert_eq!(wait["obstacle"], Value::Null, "{wait}");
        two_looks(&core).await;
        assert_eq!(role.state(&core), "at_limit");
        untyped(&role);
        assert_no_launch(&core);
        assert!(reasons(&core, &role).is_empty());
    }
}

/// adehq stops with such an agent running. Its own recovery after a reset does not take it up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_of_the_core_leaves_an_agent_that_a_person_stopped_at_its_limit() {
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    let role = stands(&core, &mut owner, &pair, "worker").await;
    stopped(&mut owner, &role).await;
    long_ago(&core, &role);
    let role = resumed(&core, &mut owner, &pair, role, json!({})).await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    drop(owner);
    core.restart();
    let _owner = core.owner().await;
    two_looks(&core).await;
    let episodes = "SELECT count(*) FROM recovery_episodes";
    let episodes: i64 = core.db().query_row(episodes, [], |row| row.get(0)).unwrap();
    assert_eq!(episodes, 0);
    assert_no_launch(&core);
}

/// What the agent does after the resume is no longer about the limit, or the limit is not its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_with_a_message_on_another_account_or_past_its_limit_stands_at_none() {
    let older = "worked under an older build";
    for case in ["message", "account", "worked", older] {
        let (mut core, _vendor, mut owner, pair) = fixture().await;
        let mut role = stands(&core, &mut owner, &pair, "worker").await;
        if case.starts_with("worked") {
            role.reports("UserPromptSubmit", json!({"prompt": "Go on"}))
                .await;
            role.reports("Stop", json!({"background_tasks": []})).await;
            wait("the end of the turn", || {
                (role.state(&core) == "waiting_input").then_some(())
            })
            .await;
        }
        core.restart();
        owner = core.owner().await;
        if case == "worked" {
            assert_eq!(marks_at_a_limit(&core, &role), 0);
        } else if case == older {
            marked_by_an_older_build(&core, &role);
        } else {
            long_ago(&core, &role);
        }
        let role = match case {
            "account" => resumed_on_the_other_account(&core, &pair, role).await,
            "message" => {
                let told = json!({"prompt": "Do something else"});
                resumed(&core, &mut owner, &pair, role, told).await
            }
            _ => resumed(&core, &mut owner, &pair, role, json!({})).await,
        };
        let shown = if case == "message" {
            "running"
        } else {
            "waiting_input"
        };
        assert_eq!(role.state(&core), shown, "{case}");
        two_looks(&core).await;
        assert_eq!(awaited(&core, &role), None, "{case}");
        let shown = waits(&mut owner, &pair, &role).await;
        assert_eq!(shown, Value::Null, "{case}");
    }
}

/// Before the reset the plan moves an agent that ended with adehq. One that a person had stopped
/// stays, until the person's first message puts it back under the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_plan_moves_an_agent_that_a_person_stopped_only_after_their_next_message() {
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    core.service().pty.test_queue_turn_gates();
    let mut left = Role::limited(&core, &mut owner, &pair, "left").await;
    let mut cut = Role::limited(&core, &mut owner, &pair, "cut").await;
    for role in [&mut left, &mut cut] {
        used_up(&core, role, now() + 60 * MINUTE).await;
    }
    stopped(&mut owner, &left).await;
    core.restart();
    owner = core.owner().await;
    core.service().pty.test_queue_turn_gates();
    left = resumed(&core, &mut owner, &pair, left, json!({})).await;
    cut = resumed(&core, &mut owner, &pair, cut, json!({})).await;
    for role in [&mut left, &mut cut] {
        assert_eq!(role.state(&core), "at_limit");
        idle(&core, &mut role.peer, &role.terminal, &role.launch).await;
    }
    pair.second.reading(&core, 10, now() + 60 * MINUTE);
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], true);

    let moved = last_launch(&core);
    assert_resume(&moved, &pair.second, &cut.launch);
    let next = json!({"id": cut.terminal["id"], "generation": 3});
    let _peer = verified_claude(&core, &next, &moved, true).await;
    wait("the end of the move", || {
        (move_states(&core, &cut.terminal) == ["done"]).then_some(())
    })
    .await;
    assert!(move_states(&core, &left.terminal).is_empty());
    assert_eq!(left.state(&core), "at_limit");
    assert_no_launch(&core);

    left.reports("UserPromptSubmit", json!({"prompt": "Go on"}))
        .await;
    left.reports("StopFailure", json!({"error": "rate_limit"}))
        .await;
    wait("the new limit", || {
        (left.state(&core) == "at_limit").then_some(())
    })
    .await;
    used_up(&core, &mut left, now() + 60 * MINUTE).await;
    // The move can follow at once and ends the confirmed idle with the generation, so only its launch
    // is there to wait for.
    report_idle(&mut left.peer, &left.terminal, &left.launch).await;
    assert_resume(&last_launch(&core), &pair.second, &left.launch);
}

/// The person moves the agent to the other account, which does not prove the session, so the move
/// brings it back.
async fn moved_and_back(core: &Core, owner: &mut Client, pair: &Pair, mut role: Role) -> Role {
    pair.second.reading(core, 10, now() + 60 * MINUTE);
    // The status line filled the only running role's account. Let its check defer the stop
    // before the idle mark can make the role eligible for it.
    wait("the full account's gate check", || {
        (traced(core, "account.gate_pending") > 0).then_some(())
    })
    .await;
    idle(core, &mut role.peer, &role.terminal, &role.launch).await;
    let args = json!({"terminal_id": role.terminal["id"], "expect_generation": 1,
        "to_account_id": pair.second.id});
    ok(&owner.mutation("account.move", args, Uuid::now_v7()).await);
    let target = last_launch(core);
    assert_resume(&target, &pair.second, &role.launch);
    // The client goes on in the file of the account it left.
    let there = json!({"terminal": {"id": role.terminal["id"], "generation": 2}});
    let mut proof = report(&there, &target.session, &transcript(&role.launch));
    proof["args"]["payload"]["source"] = json!("resume");
    proof["args"]["payload_bytes"] = json!(proof["args"]["payload"].to_string().len());
    let (mut peer, _) = core.hello(target.pid, None, FEATURES).await;
    peer.send(&proof).await;
    let launch = last_launch(core);
    assert_resume(&launch, &pair.first, &role.launch);
    let terminal = json!({"id": role.terminal["id"], "generation": 3});
    let peer = verified_claude(core, &terminal, &launch, true).await;
    wait("the end of the move", || {
        (move_states(core, &terminal) == ["failed"]).then_some(())
    })
    .await;
    Role {
        terminal,
        launch,
        peer,
        ..role
    }
}

/// A move ends the agent on both accounts with the same `closed` as a person's relaunch. Only the
/// relaunch is a person's stop, so only after it adehq leaves the agent alone when the limit has reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_that_went_back_is_no_stop_of_a_person_and_their_relaunch_is_one() {
    for moved in [true, false] {
        let (mut core, _vendor, mut owner, pair) = fixture().await;
        let mut role = stands(&core, &mut owner, &pair, "worker").await;
        role = if moved {
            moved_and_back(&core, &mut owner, &pair, role).await
        } else {
            resumed(&core, &mut owner, &pair, role, json!({})).await
        };
        assert_eq!(
            super::restart::ended(&core, &role, 1).as_deref(),
            Some("closed")
        );
        assert_eq!(role.state(&core), "at_limit");
        core.restart();
        owner = core.owner().await;
        let (_, reset) = long_ago(&core, &role);
        under_lock(&core, || {
            let later = "UPDATE recovery_marks SET resets_at = ?2 WHERE terminal_id = ?1";
            let terminal = role.terminal["id"].as_str();
            core.db().execute(later, params![terminal, reset]).unwrap();
        });
        let proved = traced(&core, PROVED);
        let named = json!({"account_id": pair.first.id});
        role = resumed(&core, &mut owner, &pair, role, named).await;
        assert_eq!(role.state(&core), "at_limit");
        allow(&mut owner, &role, "ade", &["reset"], 0).await;
        is_proved(&core, proved).await;
        if moved {
            wait("the restart by adehq", || {
                (traced(&core, "recovery.standing_restart") > 0).then_some(())
            })
            .await;
            super::restart::restarted(&core, role, reset).await;
            continue;
        }
        waits_for(&mut owner, &pair, &role, "limit_reset").await;
        two_looks(&core).await;
        assert_eq!(role.state(&core), "at_limit");
        assert_no_launch(&core);
    }
}

/// A turn begins with this message, the limit with this reset cuts it, and the client shows the
/// window used up.
async fn stops_again(core: &Core, role: &mut Role, message: &str, resets_at: i64) {
    let prompt = json!({"prompt_id": "fixture-limit", "prompt": message});
    role.reports("UserPromptSubmit", prompt).await;
    wait("the turn", || (role.state(core) == "running").then_some(())).await;
    let stop = json!({"prompt_id": "fixture-limit", "error": "rate_limit"});
    role.reports("StopFailure", stop).await;
    used_up(core, role, resets_at).await;
    wait("the proof of the stop", || {
        let stop = &adapter(core, &role.terminal)?["limit_stop"];
        (!stop["read_at"].is_null()).then_some(())
    })
    .await;
}

/// Event: a command of the agent's own ends, and Claude Code begins a turn by itself, which fails at
/// the same limit. The plan moves an agent that ended with adehq from there. One that a person had
/// stopped stays until the person writes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_that_the_client_begins_leaves_an_agent_where_its_person_stopped_it() {
    let notice = "<task-notification>\n<status>completed</status>\n</task-notification>";
    let (mut core, _vendor, mut owner, pair) = fixture().await;
    core.service().pty.test_queue_turn_gates();
    // Both start before either shows the window used up: nobody starts on a full account.
    let mut left = Role::limited(&core, &mut owner, &pair, "left").await;
    let mut cut = Role::limited(&core, &mut owner, &pair, "cut").await;
    let reset = now() + 60 * MINUTE;
    for role in [&mut left, &mut cut] {
        used_up(&core, role, reset).await;
    }
    stopped(&mut owner, &left).await;
    core.restart();
    owner = core.owner().await;
    core.service().pty.test_queue_turn_gates();
    left = resumed(&core, &mut owner, &pair, left, json!({})).await;
    cut = resumed(&core, &mut owner, &pair, cut, json!({})).await;
    for role in [&mut left, &mut cut] {
        stops_again(&core, role, notice, reset).await;
        // It has stood there since the first stop, and the client has proved the new one.
        let adapter = adapter(&core, &role.terminal).unwrap();
        let since = adapter["carried_limit"]["since"].as_i64().unwrap();
        assert_eq!(adapter["binding"]["state_since"], timestamp(since));
    }
    pair.second.reading(&core, 10, now() + 60 * MINUTE);
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], true);

    let moved = last_launch(&core);
    // Were both to move, either could be the first.
    assert!(move_states(&core, &left.terminal).is_empty());
    assert_resume(&moved, &pair.second, &cut.launch);
    let next = json!({"id": cut.terminal["id"], "generation": 3});
    let _peer = verified_claude(&core, &next, &moved, true).await;
    wait("the end of the move", || {
        (move_states(&core, &cut.terminal) == ["done"]).then_some(())
    })
    .await;
    two_looks(&core).await;
    assert!(move_states(&core, &left.terminal).is_empty());
    assert_eq!(left.state(&core), "at_limit");
    assert_no_launch(&core);

    stops_again(&core, &mut left, "Go on", reset).await;
    assert_resume(&last_launch(&core), &pair.second, &left.launch);
}
