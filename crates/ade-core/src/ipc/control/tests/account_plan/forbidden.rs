//! The owner's rules about models on an account that a request names or a person chose (pick.md,
//! calling from role and worker starts): nobody but the person starts anything new past them, and
//! a session that goes on keeps the model and effort it has.
use super::choice::Working;
use super::keep_model::{CLAUDE, HOUR, OPUS, policy};
use super::*;

const SONNET: &str = "claude-sonnet-5-5";
const FABLE: &str = "claude-fable-5-2";
/// Past two rules of the release: no Fable, and no effort above `xhigh`.
const PAST: [&str; 2] = [FABLE, "max"];
const RECOVERY: &str =
    "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n";

/// The project's PM, connected as the agent that asks.
async fn pm(core: &Core, owner: &mut Client, pair: &Pair) -> Client {
    let (_, launch) = core
        .launch(owner, &pair.project, &pair.first.id, "pm", "pm")
        .await;
    core.capability(&launch).await.0
}

fn start_args(project: &str, key: &str, named: Value) -> Value {
    let mut args = json!({"project_id":project, "role":{"key":key,"title":key},
        "client":CLAUDE, "cwd":{"kind":"project"}, "control":{"set":"worker"}});
    for (name, value) in named.as_object().unwrap() {
        args[name] = value.clone();
    }
    args
}

fn assert_runs(launch: &Launch, [model, effort]: [&str; 2]) {
    assert_model(launch, model);
    assert!(
        launch
            .args
            .windows(2)
            .any(|pair| pair == ["--effort", effort]),
        "expected {effort}: {:?}",
        launch.args
    );
}

/// A worker that `asks` starts on this account, model and effort, with a verified session.
async fn verified(
    core: &Core,
    asks: &mut Client,
    project: &str,
    account: &Account,
    pair: [&str; 2],
) -> Working {
    // The idle report starts a gate check of its own, and the cases check the gates themselves.
    core.service().pty.test_queue_turn_gates();
    let named = json!({"account_id":account.id, "model":pair[0], "effort":pair[1]});
    let args = start_args(project, "worker", named);
    let response = asks.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&response).clone();
    let launch = last_launch(core);
    assert_home(&launch, account);
    assert_runs(&launch, pair);
    let peer = verified_claude(core, &started["terminal"], &launch, false).await;
    Working {
        started,
        launch,
        peer,
    }
}

/// The same worker at its prompt.
async fn working(
    core: &Core,
    asks: &mut Client,
    project: &str,
    account: &Account,
    pair: [&str; 2],
) -> Working {
    let mut role = verified(core, asks, project, account, pair).await;
    let terminal = &role.started["terminal"];
    idle(core, &mut role.peer, terminal, &role.launch).await;
    role
}

fn pause(core: &Core, model: &str) {
    policy(core, |policy| {
        policy["paused_models"] = json!([{"client":CLAUDE, "model":model,
            "since":"2026-12-01T00:00:00Z", "reason_code":"operator_hold"}]);
    });
}

/// Refused before anything began, with a way out for the agent that reads it.
fn assert_refused(response: &Value, reason: &str) {
    let error = &response["error"];
    assert_eq!(error["details"]["reason"], reason, "{response}");
    assert_eq!(error["code"], "conflict", "{response}");
    assert_eq!(error["admitted"], false, "{response}");
    let words = error["message"].as_str().unwrap();
    assert!(words.contains("or ask the owner"), "{words}");
}

/// Event: a lead starts workers on an account it names, on models and efforts that the owner has
/// forbidden.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_starts_nobody_past_the_rules_on_the_account_it_names() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut pm = pm(&core, &mut owner, &pair).await;
    pause(&core, SONNET);

    let asked = [
        (FABLE, "medium", "fable_not_allowed"),
        (SONNET, "high", "model_paused"),
        (OPUS, "ultracode", "effort_above_ceiling"),
        (OPUS, "max", "effort_above_ceiling"),
    ];
    let mut responses = Vec::new();
    for (index, (model, effort, _)) in asked.iter().enumerate() {
        let named = json!({"account_id":pair.second.id, "model":model, "effort":effort});
        let args = start_args(&pair.project, &format!("worker-{index}"), named);
        responses.push(pm.mutation("agent.start", args, Uuid::now_v7()).await);
    }
    let reasons: Vec<_> = responses
        .iter()
        .map(|response| response["error"]["details"]["reason"].clone())
        .collect();
    assert_eq!(reasons, asked.map(|(_, _, reason)| json!(reason)));
    for (response, (_, _, reason)) in responses.iter().zip(asked) {
        assert_refused(response, reason);
    }
    assert_eq!(
        responses[3]["error"]["details"],
        json!({"reason":"effort_above_ceiling", "model":OPUS, "effort":"max", "ceiling":"xhigh"})
    );
    assert_no_launch(&core);

    let named = json!({"account_id":pair.second.id, "model":OPUS, "effort":"xhigh"});
    let args = start_args(&pair.project, "allowed", named);
    ok(&pm.mutation("agent.start", args, Uuid::now_v7()).await);
    assert_runs(&last_launch(&core), [OPUS, "xhigh"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_starts_nobody_past_the_rules_on_the_account_the_person_chose() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut pm = pm(&core, &mut owner, &pair).await;
    let allowed = [OPUS, "high"];
    let role = working(&core, &mut owner, &pair.project, &pair.second, allowed).await;
    let stopped = stop(&role.started);
    ok(&owner.mutation("agent.stop", stopped, Uuid::now_v7()).await);

    let named = json!({"model":FABLE, "effort":"medium"});
    let args = start_args(&pair.project, "worker", named);
    let refused = pm.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_refused(&refused, "fable_not_allowed");
    assert_no_launch(&core);
}

/// Event: a lead starts its stopped worker again and names no model, so the worker's saved one
/// counts. The owner has paused it since.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_starts_no_stopped_role_on_a_model_that_is_paused_since() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut pm = pm(&core, &mut owner, &pair).await;
    let saved = [SONNET, "high"];
    let role = working(&core, &mut pm, &pair.project, &pair.second, saved).await;
    let stopped = stop(&role.started);
    ok(&owner.mutation("agent.stop", stopped, Uuid::now_v7()).await);
    pause(&core, SONNET);

    let named = json!({"account_id":pair.second.id});
    let args = start_args(&pair.project, "worker", named);
    let refused = pm.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_refused(&refused, "model_paused");
    assert_no_launch(&core);
}

/// An agent restarts a worker that runs on the account the person chose for it.
async fn a_restart_is_refused(named: impl Fn(&Pair) -> Value, reason: &str) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut pm = pm(&core, &mut owner, &pair).await;
    let allowed = [OPUS, "high"];
    let role = working(&core, &mut owner, &pair.project, &pair.second, allowed).await;
    let refused = role.relaunch(&mut pm, 1, named(&pair)).await;
    assert_refused(&refused, reason);
    role.assert_untouched(&core, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_new_session_past_the_rules_on_a_named_account_leaves_the_agent_running() {
    let named = |pair: &Pair| json!({"account_id":pair.first.id, "model":FABLE, "effort":"medium"});
    a_restart_is_refused(named, "fable_not_allowed").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_new_session_past_the_rules_on_the_chosen_account_leaves_the_agent_running() {
    let named = |_: &Pair| json!({"effort":"max"});
    a_restart_is_refused(named, "effort_above_ceiling").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_restarts_no_session_on_a_forbidden_model() {
    let named =
        |pair: &Pair| json!({"session":"resume", "account_id":pair.second.id, "model":FABLE});
    a_restart_is_refused(named, "fable_not_allowed").await;
}

/// The same session on another account takes the way of a move.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_carries_no_session_to_another_account_at_a_forbidden_effort() {
    let named =
        |pair: &Pair| json!({"session":"resume", "account_id":pair.first.id, "effort":"max"});
    a_restart_is_refused(named, "effort_above_ceiling").await;
}

/// Event: the owner pauses a model while an admitted restart on it waits for the agent's turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rule_between_the_check_and_the_stop_leaves_the_agent_running() {
    for session in ["new", "resume"] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let mut pm = pm(&core, &mut owner, &pair).await;
        let runs = [OPUS, "high"];
        let mut role = working(&core, &mut owner, &pair.project, &pair.second, runs).await;
        let terminal = role.terminal().clone();
        let prompt = json!({"hook_event_name":"UserPromptSubmit",
            "session_id":role.launch.session, "prompt":"Fix the build"});
        hook(&mut role.peer, &terminal, "UserPromptSubmit", prompt).await;
        wait("the turn", || {
            (adapter(&core, &terminal)?["binding"]["state"] == "running").then_some(())
        })
        .await;

        let extra = json!({"session":session, "account_id":pair.first.id, "model":SONNET,
            "wait_ms":60_000});
        let args = role.args(1, extra);
        let op = Uuid::now_v7();
        eprintln!("trace request session={session} op={op} first={} second={}", pair.first.id, pair.second.id);
        let press = tokio::spawn(async move {
            let response = pm.mutation("agent.relaunch", args, op).await;
            eprintln!("trace reply session={session} op={op} reason={} code={}", response["error"]["details"]["reason"], response["error"]["code"]);
            response
        });
        wait("the restart to be admitted", || {
            core.db()
                .query_row(
                    "SELECT state FROM operations WHERE op_id = ?1",
                    [op.to_string()],
                    |row| row.get::<_, String>(0),
                )
                .is_ok_and(|state| state == "running")
                .then_some(())
        })
        .await;
        pause(&core, SONNET);
        eprintln!("trace admitted and paused session={session} op={op}");
        let ended = json!({"hook_event_name":"Stop", "session_id":role.launch.session});
        hook(&mut role.peer, &terminal, "Stop", ended).await;
        idle(&core, &mut role.peer, &terminal, &role.launch).await;
        let refused = press.await.unwrap();
        let reason = &refused["error"]["details"]["reason"];
        assert_eq!(reason, "model_paused", "{refused}");
        role.assert_untouched(&core, 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_starts_and_restarts_an_agent_past_the_rules() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let first = [OPUS, "high"];
    let role = working(&core, &mut owner, &pair.project, &pair.second, first).await;
    let named = json!({"account_id":pair.second.id, "model":PAST[0], "effort":PAST[1]});
    ok(&role.relaunch(&mut owner, 1, named).await);
    assert_runs(&last_launch(&core), PAST);
}

/// Event: at night the PM restarts a worker that the owner started past the rules, first with the
/// same session, then with a new one. What the owner allowed is this model, not the effort of any.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_restarts_the_owners_role_on_what_the_owner_gave_it() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut pm = pm(&core, &mut owner, &pair).await;
    let role = working(&core, &mut owner, &pair.project, &pair.second, PAST).await;

    let resumed = role.relaunch(&mut pm, 1, json!({"session":"resume"})).await;
    ok(&resumed);
    let launch = last_launch(&core);
    assert_resume(&launch, &pair.second, &role.launch);
    assert_runs(&launch, PAST);

    ok(&role.relaunch(&mut pm, 2, json!({})).await);
    let launch = last_launch(&core);
    assert_ne!(launch.session, role.launch.session);
    assert_runs(&launch, PAST);

    let other = role.relaunch(&mut pm, 3, json!({"model":OPUS})).await;
    assert_refused(&other, "effort_above_ceiling");
    role.assert_untouched(&core, 3);
}

/// Event: the owner pauses a model on which a worker of theirs already runs. The session goes on,
/// and a new one needs their word, which their own start gives.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rule_after_the_owners_start_refuses_only_an_agents_new_session() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut pm = pm(&core, &mut owner, &pair).await;
    let runs = [SONNET, "high"];
    let role = working(&core, &mut owner, &pair.project, &pair.second, runs).await;
    pause(&core, SONNET);

    let resumed = role.relaunch(&mut pm, 1, json!({"session":"resume"})).await;
    ok(&resumed);
    assert_runs(&last_launch(&core), runs);
    let refused = role.relaunch(&mut pm, 2, json!({})).await;
    assert_refused(&refused, "model_paused");
    role.assert_untouched(&core, 2);

    for (generation, asks) in [(2, &mut owner), (3, &mut pm)] {
        ok(&role.relaunch(asks, generation, json!({})).await);
        assert_runs(&last_launch(&core), runs);
    }
}

/// Event: the update to this rule finds roles whose launch says nothing about a permission, and
/// their model is forbidden.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_role_from_an_older_build_keeps_the_pair_only_if_the_owner_started_it() {
    for by_owner in [true, false] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let mut pm = pm(&core, &mut owner, &pair).await;
        let runs = [SONNET, "high"];
        let asks = if by_owner { &mut owner } else { &mut pm };
        let role = working(&core, asks, &pair.project, &pair.second, runs).await;
        core.db()
            .execute(
                "UPDATE generations SET launch = json_remove(launch, '$.allowed')
                 WHERE launch IS NOT NULL",
                [],
            )
            .unwrap();
        pause(&core, SONNET);

        let named = json!({"account_id":pair.second.id});
        let response = role.relaunch(&mut pm, 1, named).await;
        if by_owner {
            ok(&response);
            assert_runs(&last_launch(&core), runs);
        } else {
            assert_refused(&response, "model_paused");
            role.assert_untouched(&core, 1);
        }
    }
}

/// Event: a lead names the account alone, as most starts by agents do.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_without_a_model_is_judged_by_what_the_account_would_run() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut pm = pm(&core, &mut owner, &pair).await;
    let on = |account: &Account, key: &str| {
        start_args(&pair.project, key, json!({"account_id":account.id}))
    };
    // Nothing forbids the client's own default.
    let args = on(&pair.second, "plain");
    ok(&pm.mutation("agent.start", args, Uuid::now_v7()).await);
    last_launch(&core);

    let settings = json!({"model":FABLE}).to_string();
    fs::write(pair.first.home.join("settings.json"), settings).unwrap();
    let args = on(&pair.first, "by-settings");
    let refused = pm.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_refused(&refused, "fable_not_allowed");

    pause(&core, OPUS);
    let args = on(&pair.second, "by-default");
    let refused = pm.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_refused(&refused, "model_paused");
    assert_no_launch(&core);

    pause(&core, SONNET);
    let args = on(&pair.second, "by-default");
    ok(&pm.mutation("agent.start", args, Uuid::now_v7()).await);
    last_launch(&core);
}

/// Event: the computer restarts. A worker of the owner past the rules goes on, and so does a
/// lead's worker on a model that the owner has paused since.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_goes_on_past_the_rules() {
    for by_owner in [true, false] {
        let mut core = Core::start_fixture(
            FakeContainment::Cgroup,
            RECOVERY,
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
        );
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let mut pm = pm(&core, &mut owner, &pair).await;
        let (asks, runs) = if by_owner {
            (&mut owner, PAST)
        } else {
            (&mut pm, [SONNET, "high"])
        };
        let role = working(&core, asks, &pair.project, &pair.second, runs).await;
        reboot_policy(&mut owner, &role.started).await;
        if !by_owner {
            pause(&core, SONNET);
        }
        let Working {
            started,
            launch,
            peer,
        } = role;
        drop((peer, pm, owner));
        core.restart();

        let recovered = last_launch(&core);
        assert_resume(&recovered, &pair.second, &launch);
        assert_runs(&recovered, runs);
        let current = json!({"id":started["terminal"]["id"], "generation":2});
        let _proof = verified_claude(&core, &current, &recovered, true).await;
        let mut owner = core.owner().await;
        wait_recovery(&mut owner, &pair.project, &started, "recovered").await;
    }
}

/// The same session goes to another account with no picker and no person: the way of a move in a
/// project without a plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_goes_on_past_the_rules_on_another_account() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut pm = pm(&core, &mut owner, &pair).await;
    let role = working(&core, &mut owner, &pair.project, &pair.second, PAST).await;

    let args = role.args(1, json!({"session":"resume", "account_id":pair.first.id}));
    let pressed =
        tokio::spawn(async move { pm.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    let launch = last_launch(&core);
    assert_resume(&launch, &pair.first, &role.launch);
    assert_runs(&launch, PAST);
    let current = json!({"id":role.terminal()["id"], "generation":2});
    let _proof = verified_claude(&core, &current, &launch, true).await;
    assert_account(ok(&pressed.await.unwrap()), &pair.first);
}

/// Event: a lead sends the owner's worker its next round while it still runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_task_goes_on_past_the_rules() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut pm = pm(&core, &mut owner, &pair).await;
    let (lead, launch) = core
        .launch(&mut owner, &pair.project, &pair.first.id, "lead", "lead")
        .await;
    let mut lead_client = core.capability(&launch).await.0;
    let mut role = verified(&core, &mut owner, &pair.project, &pair.second, PAST).await;
    let mut worker = core.capability(&role.launch).await.0;

    let task = json!({"project_id":pair.project, "kind":"research", "title":"Report"});
    let created = pm.mutation("task.create", task, Uuid::now_v7()).await;
    let task = ok(&created)["task"]["id"].clone();
    let send = |to: &Value, purpose: &str| {
        json!({"task_id":task, "to":{"kind":"role", "role_id":to["role"]["id"]},
            "purpose":purpose, "note":"Write the report"})
    };
    let args = send(&lead, "lead");
    ok(&pm.mutation("task.dispatch", args, Uuid::now_v7()).await);
    let args = send(&role.started, "work");
    ok(&lead_client
        .mutation("task.dispatch", args.clone(), Uuid::now_v7())
        .await);
    let returned = json!({"task_id":task, "result":"ready", "summary":"Ready", "report":"Report"});
    ok(&worker
        .mutation("task.return", returned, Uuid::now_v7())
        .await);
    let queued = lead_client
        .mutation("task.dispatch", args, Uuid::now_v7())
        .await;
    assert_eq!(
        ok(&queued)["queued_dispatch"]["reason"],
        "author_running",
        "{queued}"
    );

    let terminal = role.terminal().clone();
    let ended = json!({"hook_event_name":"Stop", "session_id":role.launch.session});
    hook(&mut role.peer, &terminal, "Stop", ended).await;
    report_idle(&mut role.peer, &terminal, &role.launch).await;
    let launch = last_launch(&core);
    assert_resume(&launch, &pair.second, &role.launch);
    assert_runs(&launch, PAST);
}

/// Event: the owner's worker past the rules reaches its limit at night, and its session cannot be
/// carried to the other account. The plan opens a new one there on a model it may use, so the
/// worker goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owners_role_goes_on_when_its_session_cannot() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let role = working(&core, &mut owner, &pair.project, &pair.first, PAST).await;
    let conflicting = pair
        .second
        .home
        .join("projects/team-fixture")
        .join(format!("{}.jsonl", role.launch.session));
    fs::create_dir_all(conflicting.parent().unwrap()).unwrap();
    fs::write(conflicting, b"another history\n").unwrap();
    pair.first.reading(&core, 100, now() + HOUR);
    check_gates(&core, &pair.project);

    let next = last_launch(&core);
    assert_home(&next, &pair.second);
    assert_ne!(next.session, role.launch.session);
    assert!(
        !next
            .args
            .iter()
            .any(|arg| arg == "--resume" || arg == FABLE),
        "{:?}",
        next.args
    );
    let current = json!({"id":role.terminal()["id"], "generation":2});
    let _proof = verified_claude(&core, &current, &next, false).await;
    let finished = wait("the new session", || {
        finished_handover(&core, &role.started)
    })
    .await;
    assert_eq!(finished.0, "fresh_session");
}

/// Event: the owner's role goes on in a new session on another model, and the owner sees only that
/// the account changed. The agent's tab gets both models and what kept the old one off the new
/// account; without the plan's decision the models alone; and nothing of a session that a person
/// asked for.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_tab_says_which_model_a_role_went_on_with_and_why() {
    for (runs, reason) in [(PAST, "not_allowed"), ([SONNET, "high"], "paused")] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        pack_git(&core, true);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let role = working(&core, &mut owner, &pair.project, &pair.first, runs).await;
        if reason == "paused" {
            pause(&core, SONNET);
        }
        let conflicting = pair
            .second
            .home
            .join("projects/team-fixture")
            .join(format!("{}.jsonl", role.launch.session));
        fs::create_dir_all(conflicting.parent().unwrap()).unwrap();
        fs::write(conflicting, b"another history\n").unwrap();
        pair.first.reading(&core, 100, now() + HOUR);
        check_gates(&core, &pair.project);

        let next = last_launch(&core);
        assert_home(&next, &pair.second);
        let named = next.args.windows(2).find(|args| args[0] == "--model");
        let model = named.unwrap()[1].clone();
        assert_ne!(model, runs[0]);
        let current = json!({"id":role.terminal()["id"], "generation":2});
        let _proof = verified_claude(&core, &current, &next, false).await;
        wait("the new session", || {
            finished_handover(&core, &role.started)
        })
        .await;

        let answer = super::who_chose::shown(&core, &pair, &role.started).await;
        assert_eq!(answer["outcome"]["done"], true, "{answer}");
        let change = json!({"from":runs[0], "to":model, "reason":reason});
        assert_eq!(answer["outcome"]["model"], change, "{answer}");

        // The decision has passed its retention.
        let id = role.started["role"]["id"].as_str();
        let forget = "DELETE FROM pick_history WHERE role_id = ?1";
        assert!(core.db().execute(forget, [id]).unwrap() > 0);
        let answer = super::who_chose::shown(&core, &pair, &role.started).await;
        let change = json!({"from":runs[0], "to":model});
        assert_eq!(answer["outcome"]["model"], change, "{answer}");

        // A replacement that a person asked for has the ID of their request.
        let ask = "UPDATE role_handovers SET op_id = ?2 WHERE role_id = ?1";
        let asked = params![id, Uuid::now_v7().to_string()];
        assert_eq!(core.db().execute(ask, asked).unwrap(), 1);
        let answer = super::who_chose::shown(&core, &pair, &role.started).await;
        assert_eq!(answer["outcome"]["done"], true, "{answer}");
        assert!(answer["outcome"].get("model").is_none(), "{answer}");
    }
}
