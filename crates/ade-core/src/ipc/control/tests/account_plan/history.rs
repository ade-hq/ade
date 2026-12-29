//! What the plan chose and why (pick.md, Decision history): every case goes through a real launch
//! and reads `pick.history`, and none writes the table.
use super::*;
use crate::{store::Store, wire::common::CoreState};

const HOUR: i64 = 3_600_000;
const PROMPT: &str = "Fix the login page before the release";

/// A decision as the history tells it: its record and its events, oldest first.
#[derive(Debug, PartialEq)]
struct Kept {
    decision: Value,
    events: Vec<Value>,
}

impl Kept {
    fn states(&self) -> Vec<&str> {
        let states = self.events.iter().map(|event| event["state"].as_str());
        states.collect::<Option<_>>().unwrap()
    }

    fn last(&self) -> &Value {
        self.events.last().unwrap()
    }

    fn assert_selected(&self, account: &Account) {
        let result = &self.decision["result"];
        assert_eq!(result["kind"], "selected", "{result}");
        assert_eq!(result["selection"]["account_id"], account.id, "{result}");
    }
}

async fn history(owner: &mut Client, project: &str) -> Vec<Kept> {
    let args = json!({"project_id":project, "limit":50});
    let response = owner.req("pick.history", args).await;
    let page = ok(&response);
    assert!(page["next"].is_null(), "{page}");
    let mut kept: Vec<Kept> = Vec::new();
    for entry in page["entries"].as_array().unwrap() {
        let record = entry["record"].clone();
        if entry["kind"] == "decision" {
            let (decision, events) = (record, Vec::new());
            kept.push(Kept { decision, events });
        } else {
            let own = |kept: &&mut Kept| kept.decision["decision_id"] == record["decision_id"];
            let kept = kept.iter_mut().find(own).expect("its decision is older");
            kept.events.push(record);
        }
    }
    kept
}

/// The history once its last decision came to this state.
async fn history_at(owner: &mut Client, project: &str, state: &str) -> Vec<Kept> {
    let until = Instant::now() + BOUND;
    loop {
        let kept = history(owner, project).await;
        let last = kept.last().and_then(|kept| kept.events.last());
        if last.is_some_and(|event| event["state"] == state) {
            return kept;
        }
        assert!(Instant::now() < until, "waiting for {state}: {last:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn start_args(project: &str) -> Value {
    json!({"project_id":project, "role":{"key":"worker","title":"worker"}, "prompt":PROMPT,
        "client":"claude_code", "cwd":{"kind":"project"}, "control":{"set":"worker"}})
}

fn relaunch_args(started: &Value, extra: &Value) -> Value {
    let mut args = stop(started);
    args["session"] = json!("new");
    for (name, value) in extra.as_object().unwrap() {
        args[name] = value.clone();
    }
    args
}

/// A role the plan started on its first account, with a verified and idle session.
async fn working(core: &Core, owner: &mut Client, pair: &Pair) -> (Value, Launch, Client) {
    // The idle report starts a gate check of its own, and a late one would meet the reading that
    // the case writes next. The cases check the gates themselves.
    core.service().pty.test_queue_turn_gates();
    let response = start(owner, &pair.project, "worker").await;
    let started = ok(&response).clone();
    assert_account(&started, &pair.first);
    let launch = last_launch(core);
    let mut peer = verified_claude(core, &started["terminal"], &launch, false).await;
    idle(core, &mut peer, &started["terminal"], &launch).await;
    (started, launch, peer)
}

/// The core's own move from this generation went to the account and was verified there. Returns
/// what started the move.
fn assert_moved(core: &Core, kept: &Kept, to: &Account, from: u64) -> String {
    let (id, trigger): (String, String) = core
        .db()
        .query_row(
            "SELECT move_id, trigger FROM account_moves WHERE generation = ?1",
            [i64::try_from(from).unwrap()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    kept.assert_selected(to);
    let decision = &kept.decision;
    assert_eq!(decision["op_id"], id, "{decision}");
    assert_eq!(decision["actor"], json!({"kind":"core"}), "{decision}");
    assert_eq!(kept.states(), ["admitted", "spawned", "verified"]);
    assert!(
        kept.events
            .iter()
            .all(|event| event["generation"] == from + 1)
    );
    trigger
}

/// Event: an agent starts on the second account because the first is nearly used up, and the
/// person asks why after the core has restarted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_is_kept_once_with_its_reason_over_a_repeat_and_a_restart() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    super::choice::nearly_used(&core, &pair.first, 98, now() + HOUR);
    let op = Uuid::now_v7();
    let args = start_args(&pair.project);
    let response = owner.mutation("agent.start", args.clone(), op).await;
    let started = ok(&response).clone();
    assert_account(&started, &pair.second);
    let launch = last_launch(&core);
    let peer = verified_claude(&core, &started["terminal"], &launch, false).await;
    ok(&owner.mutation("agent.start", args, op).await);
    assert_no_launch(&core);

    let kept = history_at(&mut owner, &pair.project, "verified").await;
    let [start] = kept.as_slice() else {
        panic!("one decision for one start, got {}", kept.len());
    };
    start.assert_selected(&pair.second);
    let decision = &start.decision;
    assert_eq!(decision["op_id"], json!(op), "{decision}");
    assert_eq!(decision["actor"], json!({"kind":"owner"}), "{decision}");
    assert_eq!(decision["role_id"], started["role"]["id"], "{decision}");
    assert_eq!(decision["intent"], "new", "{decision}");
    let slowed = &decision["slowed_from"];
    assert_eq!(slowed["account_id"], pair.first.id, "{decision}");
    assert_eq!(slowed["used_percent"], 98.0, "{decision}");
    assert_eq!(start.states(), ["admitted", "spawned", "verified"]);
    assert!(start.events.iter().all(|event| event["generation"] == 1));

    let text = json!([start.decision, start.events]).to_string();
    let home = pair.second.home.to_str().unwrap();
    for private in [PROMPT, &launch.session, home, "@"] {
        let private = json!(private).to_string();
        assert!(!text.contains(private.trim_matches('"')), "{text}");
    }

    drop((peer, owner));
    core.restart();
    let mut owner = core.owner().await;
    let again = history(&mut owner, &pair.project).await;
    assert_eq!(again, kept);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_on_an_account_the_person_named_has_no_record() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut args = start_args(&pair.project);
    args["account_id"] = json!(pair.second.id);
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_account(ok(&response), &pair.second);
    assert_home(&last_launch(&core), &pair.second);
    assert!(history(&mut owner, &pair.project).await.is_empty());
}

/// Event: every account is nearly used up, the start is refused, and the same request is sent
/// again when there is room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_start_is_kept_once_and_its_operation_can_still_be_admitted() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let until = now() + HOUR;
    super::choice::nearly_used(&core, &pair.first, 98, until);
    super::choice::nearly_used(&core, &pair.second, 99, until + HOUR);
    let op = Uuid::now_v7();
    let args = start_args(&pair.project);
    for _ in 0..2 {
        let refused = owner.mutation("agent.start", args.clone(), op).await;
        assert_eq!(refused["error"]["code"], "no_account", "{refused}");
    }
    let kept = history(&mut owner, &pair.project).await;
    let [refused] = kept.as_slice() else {
        panic!("one refusal for one operation, got {}", kept.len());
    };
    let decision = &refused.decision;
    assert_eq!(decision["result"]["kind"], "refused", "{decision}");
    assert_eq!(decision["result"]["retry_at"], timestamp(until));
    assert_eq!(decision["slowed_from"]["account_id"], pair.first.id);
    assert_eq!(decision["op_id"], json!(op), "{decision}");
    assert!(decision["role_id"].is_null(), "{decision}");
    assert!(refused.events.is_empty());

    pair.first.reading(&core, 20, until);
    let response = owner.mutation("agent.start", args, op).await;
    assert_account(ok(&response), &pair.first);
    last_launch(&core);
    let kept = history(&mut owner, &pair.project).await;
    assert_eq!(kept.len(), 2);
    kept[1].assert_selected(&pair.first);
    assert_eq!(kept[1].decision["op_id"], json!(op));
}

/// Event: the machine loses power after the start was admitted and before its process exists. The
/// next core opens the database exactly as it was at that moment.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_core_lost_between_admission_and_start_leaves_an_interrupted_decision() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let service = core.service();
    let state = service.platform.paths.dirs().state.clone();
    let launch_lock = service.before_launch(&pair.first.id);
    drop(service);
    let lost = core.root.path().join("lost.sqlite3");
    let (op, args) = (Uuid::now_v7(), start_args(&pair.project));
    let starting;
    {
        let launching = launch_lock.lock().unwrap();
        let args = args.clone();
        starting = tokio::spawn(async move { owner.mutation("agent.start", args, op).await });
        wait_blocking("the admitted start", || {
            let count: i64 = core
                .db()
                .query_row("SELECT COUNT(*) FROM generations", [], |row| row.get(0))
                .unwrap();
            count == 1
        });
        core.db()
            .execute("VACUUM INTO ?1", [lost.to_str().unwrap()])
            .unwrap();
        drop(launching);
    }
    ok(&starting.await.unwrap());
    last_launch(&core);

    assert_eq!(core.lifetime.stop(BOUND).unwrap(), Stopped::Graceful);
    core.thread.take().unwrap().join().unwrap().unwrap();
    // A new file, not new contents: a connection still open to the old one would hold its lock.
    // The monitor of the launched generation runs on the test's runtime and can still hold the old
    // one for a moment after the stop; Windows refuses the removal until it lets go.
    wait_blocking("the first core's last hold on its store", || {
        fs::remove_file(state.join("ade.sqlite3")).is_ok()
    });
    for name in ["ade.sqlite3-wal", "ade.sqlite3-shm"] {
        if let Err(error) = fs::remove_file(state.join(name)) {
            assert_eq!(
                error.kind(),
                std::io::ErrorKind::NotFound,
                "{name}: {error}"
            );
        }
    }
    fs::copy(&lost, state.join("ade.sqlite3")).unwrap();
    {
        // The copy is not in WAL mode and a crashed store is: opening it once sets that.
        let platform = core.machine.another_instance();
        let guard = platform.lifetime.acquire_instance().unwrap();
        drop(Store::open(platform.paths.as_ref(), &guard).expect("the store as it was lost"));
    }
    let bin = core.root.path().canonicalize().unwrap().join("bin");
    let machine = core.machine.another_instance();
    let (service, thread) = Core::serve(
        machine,
        &bin,
        core.program_files.as_deref(),
        core.without_program_files,
        None,
    );
    core.service = service;
    core.thread = Some(thread);
    wait_blocking("the next core", || {
        core.service().status_data().core.state != CoreState::Starting
    });
    let state = core.service().status_data().core.state;
    if state != CoreState::Ready {
        let events = core.trace.0.lock().unwrap();
        let last: Vec<_> = events
            .iter()
            .rev()
            .take(12)
            .map(|event| &event.stage)
            .collect();
        panic!("the recovery ended as {state:?} after {last:?}");
    }

    // The start of the next core settles it, before anybody asks again.
    let mut owner = core.owner().await;
    let kept = history(&mut owner, &pair.project).await;
    let [start] = kept.as_slice() else {
        panic!("one decision for one start, got {}", kept.len());
    };
    start.assert_selected(&pair.first);
    assert_eq!(start.states(), ["admitted", "interrupted"]);
    assert_eq!(start.last()["generation"], 1);
    assert_eq!(start.last()["reason"], "core_crash");
    assert_eq!(start.decision["op_id"], json!(op));

    let response = owner.mutation("agent.start", args, op).await;
    assert_eq!(response["error"]["code"], "interrupted", "{response}");
    assert_no_launch(&core);
    assert_eq!(history(&mut owner, &pair.project).await, kept);
}

/// Event: the account is put on hold right after the start was admitted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hold_between_admission_and_start_is_kept_as_a_refusal_with_its_reason() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let launch_lock = core.service().before_launch(&pair.first.id);
    let (op, args) = (Uuid::now_v7(), start_args(&pair.project));
    let starting;
    {
        let launching = launch_lock.lock().unwrap();
        starting = tokio::spawn(async move { owner.mutation("agent.start", args, op).await });
        wait_blocking("the admitted start", || {
            let count: i64 = core
                .db()
                .query_row("SELECT COUNT(*) FROM generations", [], |row| row.get(0))
                .unwrap();
            count == 1
        });
        super::holds::write_hold(&super::holds::store(&core), &pair.first.id, now() + HOUR);
        drop(launching);
    }
    let refused = starting.await.unwrap();
    assert_eq!(refused["error"]["code"], "conflict", "{refused}");
    let mut owner = core.owner().await;
    let kept = history(&mut owner, &pair.project).await;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].states(), ["admitted", "refused"]);
    assert_eq!(kept[0].last()["reason"], "pick_state_changed");
    assert_eq!(kept[0].decision["op_id"], json!(op));
}

/// Event: a person stops an agent before its session was verified. Such a decision has to settle:
/// an open one is never deleted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_ends_before_its_session_is_verified_settles_its_decision() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let op = Uuid::now_v7();
    let args = start_args(&pair.project);
    let response = owner.mutation("agent.start", args, op).await;
    let started = ok(&response);
    last_launch(&core);
    let stopped = owner
        .mutation("agent.stop", stop(started), Uuid::now_v7())
        .await;
    ok(&stopped);
    let kept = history_at(&mut owner, &pair.project, "interrupted").await;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].states(), ["admitted", "spawned", "interrupted"]);
    assert_eq!(kept[0].last()["reason"], "closed");
    assert_eq!(kept[0].decision["op_id"], json!(op));
    assert_eq!(kept[0].last()["generation"], 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relaunch_is_kept_once_with_its_own_operation_and_generation() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (started, _, _peer) = working(&core, &mut owner, &pair).await;
    pair.first.reading(&core, 100, now() + HOUR);
    let op = Uuid::now_v7();
    let args = relaunch_args(&started, &json!({}));
    let response = owner.mutation("agent.relaunch", args.clone(), op).await;
    assert_account(ok(&response), &pair.second);
    let launch = last_launch(&core);
    let current = json!({"id":started["terminal"]["id"], "generation":2});
    let _proof = verified_claude(&core, &current, &launch, false).await;
    ok(&owner.mutation("agent.relaunch", args, op).await);
    assert_no_launch(&core);

    let kept = history_at(&mut owner, &pair.project, "verified").await;
    assert_eq!(kept.len(), 2);
    kept[0].assert_selected(&pair.first);
    kept[1].assert_selected(&pair.second);
    assert_eq!(kept[1].decision["op_id"], json!(op));
    assert_eq!(kept[1].decision["role_id"], started["role"]["id"]);
    assert_eq!(kept[1].states(), ["admitted", "spawned", "verified"]);
    assert!(kept[1].events.iter().all(|event| event["generation"] == 2));
}

/// Event: nobody is there when the agent reaches its limit, and the core moves it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_at_a_limit_is_kept_as_the_cores_own_under_the_id_of_the_move() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (started, source, _peer) = working(&core, &mut owner, &pair).await;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    pair.first.reading(&core, 100, now() + HOUR);
    check_gates(&core, &pair.project);
    let successor = last_launch(&core);
    assert_resume(&successor, &pair.second, &source);
    let current = json!({"id":started["terminal"]["id"], "generation":2});
    let _proof = verified_claude(&core, &current, &successor, true).await;
    let kept = history_at(&mut owner, &pair.project, "verified").await;
    let [_, moved] = kept.as_slice() else {
        panic!(
            "one decision for the start and one for the move, got {}",
            kept.len()
        );
    };
    assert_eq!(moved.decision["role_id"], started["role"]["id"]);
    assert_eq!(moved.decision["intent"], "retry");
    assert_eq!(assert_moved(&core, moved, &pair.second, 1), "relaunch");
}

/// Event: a turn ends at the limit at night. The session's own prompt tells it before any reading
/// of the account does, so this move does not come from the gate.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_at_a_limit_prompt_is_kept_as_the_cores_own_under_the_id_of_the_move() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    let response = start(&mut owner, &pair.project, "worker").await;
    let started = ok(&response);
    assert_account(started, &pair.first);
    let source = last_launch(&core);
    let terminal = &started["terminal"];
    // Not idle yet: the move may start as soon as the limit and the idle prompt are both known.
    let mut peer = verified_claude(&core, terminal, &source, false).await;
    let failure = json!({"hook_event_name":"StopFailure", "error":"rate_limit",
        "session_id":source.session});
    hook(&mut peer, terminal, "StopFailure", failure).await;
    wait("the rate-limit failure", || {
        (adapter(&core, terminal)?["binding"]["state"] == "at_limit").then_some(())
    })
    .await;
    // Without a prompt id the line is no new answer, so the account's reading keeps its room.
    let window = json!({"used_percentage":100, "resets_at":now() / 1000 + 3600});
    let payload = json!({"session_id":source.session, "rate_limits":{"five_hour":window}});
    peer.send(&json!({"t":"ntf","op":"adapter.report","args":{
        "terminal_id":terminal["id"], "generation":terminal["generation"],
        "source":"claude_statusline", "event":null, "payload":payload,
        "truncated":false, "payload_bytes":payload.to_string().len(),
    }}))
    .await;
    wait("the full window", || {
        (adapter(&core, terminal)?["binding"]["limit"]["kind"] == "usage_limit").then_some(())
    })
    .await;
    report_idle(&mut peer, terminal, &source).await;
    let successor = last_launch(&core);
    assert_resume(&successor, &pair.second, &source);
    let current = json!({"id":terminal["id"], "generation":2});
    let _proof = verified_claude(&core, &current, &successor, true).await;

    let kept = history_at(&mut owner, &pair.project, "verified").await;
    let [_, moved] = kept.as_slice() else {
        panic!(
            "one decision for the start and one for the move, got {}",
            kept.len()
        );
    };
    assert_eq!(moved.decision["role_id"], started["role"]["id"]);
    assert_eq!(moved.decision["intent"], "retry");
    assert_eq!(assert_moved(&core, moved, &pair.second, 1), "limit_prompt");
}

/// The window that the role left the account on ends now. The limit holds for an hour until this
/// is called, so a slow machine cannot reach the reset before the move away is made.
fn end_window(core: &Core, account: &Account, started: &Value) {
    let reset = now() - 1_000;
    account.reading(core, 20, reset + FIVE_HOURS);
    let mut db = core.db();
    let stored = db.transaction().unwrap();
    let left = stored
        .execute(
            "UPDATE account_departures SET until = ?3 WHERE role_key = ?1 AND account_id = ?2",
            params![started["role"]["id"].as_str(), account.id, reset],
        )
        .unwrap();
    let stopped = stored
        .execute(
            "UPDATE generations
             SET launch = json_replace(launch, '$.adapter.binding.gate_stop.resets_at', ?2)
             WHERE terminal_id = ?1 AND n = 1
               AND json_type(launch, '$.adapter.binding.gate_stop.resets_at') = 'text'",
            params![started["terminal"]["id"].as_str(), timestamp(reset)],
        )
        .unwrap();
    assert_eq!((left, stopped), (1, 1));
    stored.commit().unwrap();
}

/// Event: the preferred account's window resets at night and the core brings the agent back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_return_to_the_preferred_account_is_a_decision_of_its_own() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    // This helper names the account of the first start, so that start has no record.
    let (started, second, mut peer) = move_at_gate(&core, &mut owner, &pair, now() + HOUR).await;
    approve_claude_copy(&core, &pair.project, &[&pair.first]);
    let current = json!({"id":started["terminal"]["id"], "generation":2});
    end_window(&core, &pair.first, &started);
    observe_clear(&core, &pair).await;
    // The idle report can start the return before its own state is seen here.
    report_idle(&mut peer, &current, &second).await;
    wait("the idle boundary or the return", || {
        let idle = adapter(&core, &current)
            .is_some_and(|state| !state["binding"]["idle_confirmed_at"].is_null());
        (idle || move_states(&core, &current).len() == 2).then_some(())
    })
    .await;
    check_gates(&core, &pair.project);
    let resumed = last_launch(&core);
    assert_resume(&resumed, &pair.first, &second);
    let returned = json!({"id":started["terminal"]["id"], "generation":3});
    let _proof = verified_claude(&core, &returned, &resumed, true).await;

    let kept = history_at(&mut owner, &pair.project, "verified").await;
    let [away, back] = kept.as_slice() else {
        panic!("one decision for each move, got {}", kept.len());
    };
    assert_moved(&core, away, &pair.second, 1);
    assert_moved(&core, back, &pair.first, 2);
    assert_eq!(back.decision["role_id"], started["role"]["id"]);
    // It leaves no limit behind, so it is a choice among all accounts and not a retry.
    assert_eq!(back.decision["intent"], "new");
}

/// Event: the agent reaches its limit and the other account is on hold.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_with_nowhere_to_go_is_kept_as_a_refusal_of_the_role() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (started, _, _peer) = working(&core, &mut owner, &pair).await;
    super::holds::hold(&core, &pair.project, &pair.second).await;
    pair.first.reading(&core, 100, now() + HOUR);
    check_gates(&core, &pair.project);
    let until = Instant::now() + BOUND;
    let kept = loop {
        let kept = history(&mut owner, &pair.project).await;
        if kept.len() > 1 {
            break kept;
        }
        assert!(Instant::now() < until, "waiting for the refusal");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(kept.len(), 2);
    let decision = &kept[1].decision;
    assert_eq!(decision["result"]["kind"], "refused", "{decision}");
    assert_eq!(decision["actor"], json!({"kind":"core"}), "{decision}");
    assert_eq!(decision["role_id"], started["role"]["id"], "{decision}");
    let considered = decision["considered"].as_array().unwrap();
    let held = considered.iter().any(|row| {
        let blockers = row["blockers"].as_array().unwrap();
        row["account_id"] == pair.second.id
            && blockers.iter().any(|by| by["reason"] == "account_held")
    });
    assert!(held, "{decision}");
    assert_no_launch(&core);
}

/// Event: a person replaces an agent, reads the pack and confirms it. The two requests are one
/// choice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replacement_is_one_decision_from_the_request_to_the_confirmed_start() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    // Nothing moves on its own here: the press does it.
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let (started, _, _peer) = working(&core, &mut owner, &pair).await;
    pair.first.reading(&core, 100, now() + HOUR);
    let op = Uuid::now_v7();
    let args = relaunch_args(
        &started,
        &json!({"handover":{"note":"skip", "confirm":true}}),
    );
    let response = owner.mutation("agent.relaunch", args.clone(), op).await;
    let handover = &ok(&response)["handover"];
    assert_eq!(handover["phase"], "confirming", "{response}");
    let kept = history(&mut owner, &pair.project).await;
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[1].states(), ["admitted"]);

    let confirm = json!({"role_id":started["role"]["id"], "handover_id":handover["id"],
        "action":"start", "pack_sha256":handover["pack_sha256"]});
    // The answer may wait for the session.
    let confirming = tokio::spawn(async move {
        let id = Uuid::now_v7();
        let response = owner.mutation("agent.handover_confirm", confirm, id).await;
        (response, owner)
    });
    let launch = last_launch(&core);
    assert_home(&launch, &pair.second);
    let current = json!({"id":started["terminal"]["id"], "generation":2});
    let _proof = verified_claude(&core, &current, &launch, false).await;
    let (response, mut owner) = confirming.await.unwrap();
    ok(&response);
    ok(&owner.mutation("agent.relaunch", args, op).await);

    let kept = history_at(&mut owner, &pair.project, "verified").await;
    assert_eq!(kept.len(), 2);
    kept[1].assert_selected(&pair.second);
    assert_eq!(kept[1].decision["op_id"], json!(op));
    assert_eq!(kept[1].states(), ["admitted", "spawned", "verified"]);
    assert!(kept[1].events.iter().all(|event| event["generation"] == 2));
}

/// Event: a person takes an agent off their own model server, in a project whose plan prefers the
/// second account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replacement_off_a_persons_server_starts_on_the_plans_account() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (started, _, _peer) = working(&core, &mut owner, &pair).await;
    // The role is kept as one that runs on a server of the person's own.
    let local = json!({"address":"http://127.0.0.1:1/v1", "model":"work"});
    let kept_as_local = "UPDATE roles SET local = ?1 WHERE id = ?2";
    let role = started["role"]["id"].as_str().unwrap();
    core.db()
        .execute(kept_as_local, params![local.to_string(), role])
        .unwrap();
    let accounts = [(&pair.second, None), (&pair.first, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let args = relaunch_args(
        &started,
        &json!({"handover":{"note":"skip", "confirm":true}}),
    );
    let response = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    let to = &ok(&response)["handover"]["to"];
    assert_eq!(to["account_id"], pair.second.id, "{response}");
    assert_eq!(to["model"], "claude-sonnet-5-5", "{response}");
    // The plan's pick goes with the start, and with it the guard against metered accounts.
    let kept = history(&mut owner, &pair.project).await;
    assert_eq!(kept.len(), 2);
    kept[1].assert_selected(&pair.second);
}

/// Event: a person asks for a replacement and thinks better of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancelled_replacement_settles_without_a_generation() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let (started, _, _peer) = working(&core, &mut owner, &pair).await;
    let args = relaunch_args(
        &started,
        &json!({"handover":{"note":"skip", "confirm":true}}),
    );
    let op = Uuid::now_v7();
    let response = owner.mutation("agent.relaunch", args, op).await;
    let cancel = json!({"role_id":started["role"]["id"], "action":"cancel",
        "handover_id":ok(&response)["handover"]["id"]});
    let response = owner
        .mutation("agent.handover_confirm", cancel, Uuid::now_v7())
        .await;
    ok(&response);
    let kept = history(&mut owner, &pair.project).await;
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[1].states(), ["admitted", "interrupted"]);
    assert_eq!(kept[1].last()["reason"], "cancelled");
    // The request that asked for the replacement, not the one that cancelled it.
    assert_eq!(kept[1].decision["op_id"], json!(op));
    // The next start gets this number, so the reason must not pass for its own.
    assert!(kept[1].last()["generation"].is_null());
    assert_no_launch(&core);
}

/// Event: the machine reboots while the agent's account is used up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_on_another_account_is_kept_as_the_cores_own() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (started, source, peer) = working(&core, &mut owner, &pair).await;
    reboot_policy(&mut owner, &started).await;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    pair.first.reading(&core, 100, now() + HOUR);
    drop((peer, owner));
    core.restart();
    let successor = last_launch(&core);
    assert_resume(&successor, &pair.second, &source);
    let current = json!({"id":started["terminal"]["id"], "generation":2});
    let _proof = verified_claude(&core, &current, &successor, true).await;
    let mut owner = core.owner().await;
    let kept = history_at(&mut owner, &pair.project, "verified").await;
    assert_eq!(kept.len(), 2);
    kept[1].assert_selected(&pair.second);
    assert_eq!(kept[1].decision["actor"], json!({"kind":"core"}));
    let attempt: String = core
        .db()
        .query_row(
            "SELECT op_id FROM recovery_history WHERE kind = 'attempt' AND to_generation = 2",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kept[1].decision["op_id"], attempt);
    assert_eq!(kept[1].states(), ["admitted", "spawned", "verified"]);
    assert!(kept[1].events.iter().all(|event| event["generation"] == 2));
}
