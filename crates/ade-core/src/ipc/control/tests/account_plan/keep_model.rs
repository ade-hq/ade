//! An agent keeps its model and effort when its work goes to another account (pick.md, "The
//! agent's own model and effort"). Each case reads the policy in force first, so that none passes
//! because the kind's table has the pair.
use super::*;
use crate::pick::Kind;

pub(super) const HOUR: i64 = 3_600_000;
pub(super) const OPUS: &str = "claude-opus-5-5";
const SONNET: &str = "claude-sonnet-5-5";
pub(super) const SOL: &str = "gpt-6.2-sol";
pub(super) const CLAUDE: &str = "claude_code";

/// An agent that somebody started on this account, model and effort, idle in a verified session.
struct Named {
    started: Value,
    launch: Launch,
    peer: Client,
}

impl Named {
    async fn start(
        core: &Core,
        owner: &mut Client,
        project: &str,
        account: &Account,
        [model, effort]: [&str; 2],
    ) -> Self {
        // The idle report starts a gate check of its own, and the cases check the gates themselves.
        core.service().pty.test_queue_turn_gates();
        let args = json!({"project_id":project, "role":{"key":"worker","title":"worker"},
            "client":CLAUDE, "account_id":account.id, "model":model, "effort":effort,
            "cwd":{"kind":"project"}, "control":{"set":"worker"}});
        let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        let started = ok(&response).clone();
        let launch = last_launch(core);
        assert_home(&launch, account);
        assert_on(core, &started, &launch, [model, effort]).await;
        let mut peer = verified_claude(core, &started["terminal"], &launch, false).await;
        idle(core, &mut peer, &started["terminal"], &launch).await;
        Self {
            started,
            launch,
            peer,
        }
    }

    fn terminal(&self, generation: u64) -> Value {
        json!({"id":self.started["terminal"]["id"], "generation":generation})
    }

    /// The account reaches its limit and the gate stops the agent there.
    fn at_the_gate(&self, core: &Core, project: &str, account: &Account) {
        account.reading(core, 100, now() + HOUR);
        check_gates(core, project);
    }
}

/// The kind's table does not offer the pair, in the policy as it is now.
pub(super) fn assert_unlisted(core: &Core, project: &str, [model, effort]: [&str; 2]) {
    let service = core.service();
    let handle = service.store_handle().unwrap();
    let config = &service.platform.paths.dirs().config;
    let policy = crate::pick::load(config, &handle.lock().unwrap()).unwrap();
    let table = policy.options(project, Kind::Implementation);
    assert!(!table.is_empty());
    for option in table {
        let listed = option.effort.map(crate::pick::Effort::name);
        assert!(
            option.model != model || listed != Some(effort),
            "the table has {model} at {effort}"
        );
    }
}

fn saved_pair(core: &Core, started: &Value) -> [String; 3] {
    core.db()
        .query_row(
            "SELECT client, model, effort FROM roles WHERE id = ?1",
            [started["role"]["id"].as_str()],
            |row| Ok([row.get(0)?, row.get(1)?, row.get(2)?]),
        )
        .unwrap()
}

/// The pair reached the store: a move saves it once the new session is verified.
async fn assert_saved(core: &Core, started: &Value, pair: [&str; 3]) {
    let until = Instant::now() + BOUND;
    loop {
        let saved = saved_pair(core, started);
        if saved == pair {
            return;
        }
        assert!(Instant::now() < until, "expected {pair:?}, saved {saved:?}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn assert_started_on(launch: &Launch, [model, effort]: [&str; 2]) {
    for pair in [["--model", model], ["--effort", effort]] {
        assert!(
            launch.args.windows(2).any(|args| args == pair),
            "expected {pair:?}: {:?}",
            launch.args
        );
    }
}

/// The client was started on the pair, and the role keeps it.
pub(super) async fn assert_on(core: &Core, started: &Value, launch: &Launch, pair: [&str; 2]) {
    assert_started_on(launch, pair);
    assert_saved(core, started, [CLAUDE, pair[0], pair[1]]).await;
}

/// The role's choices as the history keeps them, oldest first.
pub(super) fn decisions(core: &Core, started: &Value) -> Vec<Value> {
    let db = core.db();
    let mut rows = db
        .prepare(
            "SELECT json_extract(data, '$.record') FROM pick_history
             WHERE role_id = ?1 AND op_id IS NOT NULL ORDER BY seq",
        )
        .unwrap();
    rows.query_map([started["role"]["id"].as_str()], |row| {
        row.get::<_, String>(0)
    })
    .unwrap()
    .map(|record| serde_json::from_str(&record.unwrap()).unwrap())
    .collect()
}

pub(super) fn reasons<'a>(
    decision: &'a Value,
    account: &Account,
    [model, effort]: [&str; 2],
) -> Vec<&'a str> {
    let considered = decision["considered"].as_array().unwrap();
    let row = considered
        .iter()
        .find(|row| {
            row["account_id"] == account.id
                && row["tuple"]["model"] == model
                && row["tuple"]["effort"] == effort
        })
        .unwrap_or_else(|| panic!("{model} at {effort} was not weighed there: {decision}"));
    let blockers = row["blockers"].as_array().unwrap().iter();
    blockers
        .map(|blocker| blocker["reason"].as_str().unwrap())
        .collect()
}

fn own(model: &str, effort: &str) -> Value {
    json!({"client":CLAUDE, "model":model, "effort":effort})
}

/// The owner's policy as the release has it, with a change.
pub(super) fn policy(core: &Core, change: impl FnOnce(&mut Value)) {
    let release = crate::pick::ActivePolicy::release();
    let mut policy = serde_json::to_value(&*release).unwrap();
    change(&mut policy);
    core.write_pick_policy(&policy.to_string());
}

/// The window that the agent left the account on ends now.
pub(super) fn window_ends(core: &Core, account: &Account, started: &Value, generation: u64) {
    let reset = now() - 1_000;
    account.reading(core, 20, reset + FIVE_HOURS);
    let db = core.db();
    db.execute(
        "UPDATE account_departures SET until = ?3 WHERE role_key = ?1 AND account_id = ?2",
        params![started["role"]["id"].as_str(), account.id, reset],
    )
    .unwrap();
    let stopped = db
        .execute(
            "UPDATE generations
             SET launch = json_replace(launch, '$.adapter.binding.gate_stop.resets_at', ?3)
             WHERE terminal_id = ?1 AND n = ?2
               AND json_type(launch, '$.adapter.binding.gate_stop.resets_at') = 'text'",
            params![
                started["terminal"]["id"].as_str(),
                i64::try_from(generation).unwrap(),
                timestamp(reset)
            ],
        )
        .unwrap();
    assert_eq!(stopped, 1);
}

/// Event: a lead started a worker on a pair the table does not have, and its account is used up
/// at night. One effort is lower than the table's, one model needs the owner's word for new
/// agents, and one is newer than this build.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_at_a_gate_keeps_the_agents_own_model_and_effort() {
    for pair in [
        [OPUS, "medium"],
        ["claude-fable-5-2", "medium"],
        ["claude-opus-5-6", "high"],
    ] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let two = Pair::claude(&core, &mut owner, false).await;
        assert_unlisted(&core, &two.project, pair);
        let agent = Named::start(&core, &mut owner, &two.project, &two.first, pair).await;
        approve_claude_copy(&core, &two.project, &[&two.second]);
        agent.at_the_gate(&core, &two.project, &two.first);
        let moved = last_launch(&core);
        assert_resume(&moved, &two.second, &agent.launch);
        assert_started_on(&moved, pair);
        let _proof = verified_claude(&core, &agent.terminal(2), &moved, true).await;
        wait("the move to settle", || {
            (move_states(&core, &agent.terminal(2)) == ["done"]).then_some(())
        })
        .await;
        assert_saved(&core, &agent.started, [CLAUDE, pair[0], pair[1]]).await;
        let made = decisions(&core, &agent.started);
        assert_eq!(made.len(), 1);
        assert_eq!(made[0]["intent"], "retry");
        assert!(made[0]["own"].is_null(), "{}", made[0]);
        assert_no_launch(&core);
    }
}

/// Event: a turn ends at the limit, and the session's own prompt tells it before any reading.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_at_a_limit_prompt_keeps_the_agents_own_model_and_effort() {
    let pair = [OPUS, "medium"];
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let two = Pair::claude(&core, &mut owner, false).await;
    assert_unlisted(&core, &two.project, pair);
    let mut agent = Named::start(&core, &mut owner, &two.project, &two.first, pair).await;
    approve_claude_copy(&core, &two.project, &[&two.second]);
    let terminal = agent.terminal(1);
    let failure = json!({"hook_event_name":"StopFailure", "error":"rate_limit",
        "session_id":agent.launch.session});
    hook(&mut agent.peer, &terminal, "StopFailure", failure).await;
    wait("the rate-limit failure", || {
        (adapter(&core, &terminal)?["binding"]["state"] == "at_limit").then_some(())
    })
    .await;
    let window = json!({"used_percentage":100, "resets_at":now() / 1000 + 3600});
    let payload = json!({"session_id":agent.launch.session, "rate_limits":{"five_hour":window}});
    let status = json!({"t":"ntf","op":"adapter.report","args":{
        "terminal_id":terminal["id"], "generation":1,
        "source":"claude_statusline", "event":null, "payload":payload,
        "truncated":false, "payload_bytes":payload.to_string().len(),
    }});
    agent.peer.send(&status).await;
    wait("the full window", || {
        (adapter(&core, &terminal)?["binding"]["limit"]["kind"] == "usage_limit").then_some(())
    })
    .await;
    report_idle(&mut agent.peer, &terminal, &agent.launch).await;
    let moved = last_launch(&core);
    assert_resume(&moved, &two.second, &agent.launch);
    assert_started_on(&moved, pair);
    let _proof = verified_claude(&core, &agent.terminal(2), &moved, true).await;
    wait("the move to settle", || {
        (move_states(&core, &terminal) == ["done"]).then_some(())
    })
    .await;
    assert_saved(&core, &agent.started, [CLAUDE, OPUS, "medium"]).await;
    assert_no_launch(&core);
}

/// Event: the preferred account resets, and the core brings the agent back to it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failback_keeps_the_agents_own_model_and_effort() {
    let pair = [OPUS, "medium"];
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let two = Pair::claude(&core, &mut owner, false).await;
    assert_unlisted(&core, &two.project, pair);
    let agent = Named::start(&core, &mut owner, &two.project, &two.first, pair).await;
    approve_claude_copy(&core, &two.project, &[&two.second]);
    agent.at_the_gate(&core, &two.project, &two.first);
    let away = last_launch(&core);
    assert_resume(&away, &two.second, &agent.launch);
    let mut peer = verified_claude(&core, &agent.terminal(2), &away, true).await;
    wait("the move away to settle", || {
        (move_states(&core, &agent.terminal(2)) == ["done"]).then_some(())
    })
    .await;
    idle(&core, &mut peer, &agent.terminal(2), &away).await;
    approve_claude_copy(&core, &two.project, &[&two.first]);
    window_ends(&core, &two.first, &agent.started, 1);
    check_gates(&core, &two.project);
    let back = last_launch(&core);
    assert_resume(&back, &two.first, &away);
    assert_started_on(&back, pair);
    let _proof = verified_claude(&core, &agent.terminal(3), &back, true).await;
    wait("the return to settle", || {
        (move_states(&core, &agent.terminal(3)) == ["done", "done"]).then_some(())
    })
    .await;
    assert_saved(&core, &agent.started, [CLAUDE, OPUS, "medium"]).await;
    let made = decisions(&core, &agent.started);
    assert_eq!(made[1]["intent"], "new");
    assert!(made[1]["own"].is_null(), "{}", made[1]);
    assert_no_launch(&core);
}

/// Event: the computer restarts while the agent's account is used up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_on_another_account_keeps_the_agents_own_model_and_effort() {
    let pair = [SONNET, "xhigh"];
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let two = Pair::claude(&core, &mut owner, false).await;
    assert_unlisted(&core, &two.project, pair);
    let agent = Named::start(&core, &mut owner, &two.project, &two.first, pair).await;
    reboot_policy(&mut owner, &agent.started).await;
    approve_claude_copy(&core, &two.project, &[&two.second]);
    two.first.reading(&core, 100, now() + HOUR);
    let terminal = agent.terminal(2);
    let Named {
        started,
        launch,
        peer,
    } = agent;
    drop(peer);
    core.restart();
    let recovered = last_launch(&core);
    assert_resume(&recovered, &two.second, &launch);
    assert_started_on(&recovered, pair);
    let _proof = verified_claude(&core, &terminal, &recovered, true).await;
    let mut owner = core.owner().await;
    wait_recovery(&mut owner, &two.project, &started, "recovered").await;
    assert_saved(&core, &started, [CLAUDE, SONNET, "xhigh"]).await;
    assert_no_launch(&core);
}

/// A Codex session with a turn of conversation, which a handover needs.
fn write_codex_turn(account: &Account, launch: &Launch) {
    write_codex_rollout(account, launch);
    let dir = account.home.join("sessions/2026/12/18");
    let path = dir.join(format!(
        "rollout-2026-12-18T00-00-00-{}.jsonl",
        launch.session
    ));
    let mut text = fs::read_to_string(&path).unwrap();
    for (role, kind, words) in [
        ("user", "input_text", "Fix the project build"),
        ("assistant", "output_text", "The build is fixed."),
    ] {
        let row = json!({"type":"response_item", "timestamp":timestamp(now()), "payload":{
            "type":"message", "role":role, "content":[{"type":kind, "text":words}]}});
        text.push_str(&format!("{row}\n"));
    }
    fs::write(path, text).unwrap();
}

/// Event: the only Claude account of the plan is used up, so the agent goes on in Codex, and in
/// the morning the account has room again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_model_is_told_with_its_reason_and_ends_when_the_account_is_back() {
    let pair = [OPUS, "medium"];
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let codex = fake_codex(&core);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let claude = Account::register(
        &core,
        &mut owner,
        "claude",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let other = Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
    other.catalogue(&[SOL]);
    for account in [&claude, &other] {
        account.reading(&core, 20, now() + HOUR);
    }
    plan(
        &core,
        &project,
        &[(&claude, None), (&other, None)],
        &[],
        true,
    );
    assert_unlisted(&core, &project, pair);
    let agent = Named::start(&core, &mut owner, &project, &claude, pair).await;
    agent.at_the_gate(&core, &project, &claude);
    let away = codex
        .recv_timeout(BOUND)
        .expect("the agent goes on in Codex");
    assert_model(&away, SOL);
    write_codex_turn(&other, &away);
    let terminal = agent.terminal(2);
    prove_codex(&core, &terminal, &away, false).await;
    assert_saved(&core, &agent.started, ["codex", SOL, "high"]).await;
    let made = decisions(&core, &agent.started);
    assert_eq!(made[0]["own"], own(OPUS, "medium"), "{}", made[0]);
    assert_eq!(made[0]["considered"][0]["tuple"], own(OPUS, "medium"));
    assert!(reasons(&made[0], &claude, pair).contains(&"vendor_limit_reached"));

    wait("the Codex session can be read", || {
        (adapter(&core, &terminal)?["binding"]["session"]["resumable"] == true).then_some(())
    })
    .await;
    codex_notify(&mut owner, &terminal, &away.session).await;
    window_ends(&core, &claude, &agent.started, 1);
    check_gates(&core, &project);
    let back = last_launch(&core);
    assert_home(&back, &claude);
    assert_started_on(&back, pair);
    let _proof = verified_claude(&core, &agent.terminal(3), &back, false).await;
    assert_saved(&core, &agent.started, [CLAUDE, OPUS, "medium"]).await;
    let made = decisions(&core, &agent.started);
    assert_eq!(made.len(), 2);
    assert_eq!(made[1]["intent"], "new");
    assert!(made[1]["own"].is_null(), "{}", made[1]);
    assert_no_launch(&core);
}

/// Event: every subscription is used up at night, and what is left in the plan charges for use:
/// an API key, and a subscription whose owner never said that it has no overage. Neither takes
/// the agent's own pair, its pair of now or one of the table, in either pool.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_that_can_charge_takes_no_work_on_any_model() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let codex = fake_codex(&core);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let claude = Account::register(
        &core,
        &mut owner,
        "claude",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let other = Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
    let key = Account::register(&core, &mut owner, "key", AccountClient::ClaudeCode, true).await;
    let codex_key =
        Account::register(&core, &mut owner, "codex-key", AccountClient::Codex, true).await;
    let path = core.root.path().join("overage");
    fs::create_dir_all(&path).unwrap();
    let response = owner
        .mutation(
            "account.register",
            json!({"client":CLAUDE, "kind":"subscription", "path":path, "label":"overage",
                "overage":"possible"}),
            Uuid::now_v7(),
        )
        .await;
    let overage = Account::from_response(&response, AccountClient::ClaudeCode);
    for account in [&other, &codex_key] {
        account.catalogue(&[SOL]);
    }
    for account in [&claude, &other, &key, &codex_key, &overage] {
        account.reading(&core, 20, now() + HOUR);
    }
    plan(
        &core,
        &project,
        &[(&claude, None), (&key, None)],
        &[&overage, &codex_key, &other],
        true,
    );
    let pair = [OPUS, "medium"];
    let agent = Named::start(&core, &mut owner, &project, &claude, pair).await;
    agent.at_the_gate(&core, &project, &claude);
    let away = codex
        .recv_timeout(BOUND)
        .expect("the subscription in the overflow takes the agent");
    assert_eq!(
        away.env.get(OsStr::new("CODEX_HOME")),
        Some(other.home.as_os_str())
    );
    write_codex_turn(&other, &away);
    let terminal = agent.terminal(2);
    prove_codex(&core, &terminal, &away, false).await;
    assert_saved(&core, &agent.started, ["codex", SOL, "high"]).await;
    let made = decisions(&core, &agent.started);
    let charging = [
        (&key, pair),
        (&overage, pair),
        (&key, [SONNET, "high"]),
        (&overage, [SONNET, "high"]),
        (&codex_key, [SOL, "high"]),
    ];
    for (account, pair) in charging {
        assert!(reasons(&made[0], account, pair).contains(&"metered"));
    }

    wait("the Codex session can be read", || {
        (adapter(&core, &terminal)?["binding"]["session"]["resumable"] == true).then_some(())
    })
    .await;
    codex_notify(&mut owner, &terminal, &away.session).await;
    agent.at_the_gate(&core, &project, &other);
    let refused = wait("the refusal of every account", || {
        let last = decisions(&core, &agent.started).pop()?;
        (last["result"]["kind"] == "refused").then_some(last)
    })
    .await;
    for (account, pair) in charging {
        assert!(reasons(&refused, account, pair).contains(&"metered"));
    }
    assert!(codex.recv_timeout(Duration::from_millis(500)).is_err());
    assert_no_launch(&core);
}

/// Event: the owner lowers the effort for a day while the agent works, and raises it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lower_ceiling_lowers_the_effort_and_keeps_the_model_until_it_is_raised() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let two = Pair::claude(&core, &mut owner, false).await;
    let pair = [OPUS, "xhigh"];
    let agent = Named::start(&core, &mut owner, &two.project, &two.first, pair).await;
    policy(&core, |policy| {
        policy["owner"]["effort_ceiling"] = json!("medium");
    });
    for pair in [pair, [OPUS, "medium"]] {
        assert_unlisted(&core, &two.project, pair);
    }
    approve_claude_copy(&core, &two.project, &[&two.second]);
    agent.at_the_gate(&core, &two.project, &two.first);
    let lowered = last_launch(&core);
    assert_resume(&lowered, &two.second, &agent.launch);
    assert_started_on(&lowered, [OPUS, "medium"]);
    let mut peer = verified_claude(&core, &agent.terminal(2), &lowered, true).await;
    wait("the first move to settle", || {
        (move_states(&core, &agent.terminal(2)) == ["done"]).then_some(())
    })
    .await;
    assert_saved(&core, &agent.started, [CLAUDE, OPUS, "medium"]).await;
    let made = decisions(&core, &agent.started);
    assert_eq!(made[0]["own"], own(OPUS, "xhigh"), "{}", made[0]);

    idle(&core, &mut peer, &agent.terminal(2), &lowered).await;
    policy(&core, |_| {});
    approve_claude_copy(&core, &two.project, &[&two.first]);
    window_ends(&core, &two.first, &agent.started, 1);
    agent.at_the_gate(&core, &two.project, &two.second);
    let raised = last_launch(&core);
    assert_resume(&raised, &two.first, &agent.launch);
    assert_started_on(&raised, pair);
    let _proof = verified_claude(&core, &agent.terminal(3), &raised, true).await;
    wait("the second move to settle", || {
        (move_states(&core, &agent.terminal(3)) == ["done", "done"]).then_some(())
    })
    .await;
    assert_saved(&core, &agent.started, [CLAUDE, OPUS, "xhigh"]).await;
    assert!(decisions(&core, &agent.started)[1]["own"].is_null());
    assert_no_launch(&core);
}

/// Event: the owner pauses a model while an agent works on it. Its session goes on, and where the
/// other account cannot take the session over, no new one starts on the paused model.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_model_goes_on_in_its_session_and_starts_no_new_one() {
    let pair = [OPUS, "medium"];
    for carried in [true, false] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        pack_git(&core, true);
        let mut owner = core.owner().await;
        let two = Pair::claude(&core, &mut owner, false).await;
        assert_unlisted(&core, &two.project, pair);
        let agent = Named::start(&core, &mut owner, &two.project, &two.first, pair).await;
        policy(&core, |policy| {
            policy["paused_models"] = json!([{"client":CLAUDE, "model":OPUS,
                "since":"2026-12-01T00:00:00Z", "reason_code":"operator_hold"}]);
        });
        if !carried {
            let name = format!("{}.jsonl", agent.launch.session);
            let history = two.second.home.join("projects/team-fixture").join(name);
            fs::create_dir_all(history.parent().unwrap()).unwrap();
            fs::write(history, b"another history\n").unwrap();
        }
        if carried {
            approve_claude_copy(&core, &two.project, &[&two.second]);
        }
        agent.at_the_gate(&core, &two.project, &two.first);
        let moved = last_launch(&core);
        let made = decisions(&core, &agent.started);
        if carried {
            assert_resume(&moved, &two.second, &agent.launch);
            assert_started_on(&moved, pair);
            assert!(made[0]["own"].is_null(), "{}", made[0]);
        } else {
            assert_home(&moved, &two.second);
            assert_ne!(moved.session, agent.launch.session);
            assert_started_on(&moved, [SONNET, "high"]);
            assert_eq!(made[0]["own"], own(OPUS, "medium"), "{}", made[0]);
            assert!(reasons(&made[0], &two.second, pair).contains(&"model_paused"));
        }
        let _proof = verified_claude(&core, &agent.terminal(2), &moved, carried).await;
        let saved = if carried { pair } else { [SONNET, "high"] };
        assert_saved(&core, &agent.started, [CLAUDE, saved[0], saved[1]]).await;
        assert_no_launch(&core);
    }
}

/// Event: the account of an agent at `ultracode` is used up, and a person restarts the same session
/// by the plan on a model they name. The effort counts as `max`: it runs there where the owner's
/// ceiling allows it, and is refused with the reason where not. It never becomes `medium`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_on_a_named_model_does_not_lower_the_effort_without_a_word() {
    for allowed in [true, false] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let two = Pair::claude(&core, &mut owner, false).await;
        // Nothing moves on its own here: the press does it.
        let accounts = [(&two.first, None), (&two.second, None)];
        plan(&core, &two.project, &accounts, &[], false);
        let pair = [SONNET, "ultracode"];
        let agent = Named::start(&core, &mut owner, &two.project, &two.first, pair).await;
        let org = Uuid::now_v7();
        claude_copy_organizations(&agent.launch, &two.second, org, org);
        if allowed {
            policy(&core, |policy| {
                policy["owner"]["effort_ceiling"] = json!("max");
            });
        }
        two.first.reading(&core, 100, now() + HOUR);
        let args = json!({"role_id":agent.started["role"]["id"], "expect_generation":1,
            "grace_ms":0, "session":"resume", "by_plan":true, "model":OPUS});
        if allowed {
            // The answer comes once the session is proven on the other account.
            let pressed = tokio::spawn(async move {
                owner.mutation("agent.relaunch", args, Uuid::now_v7()).await
            });
            let launch = last_launch(&core);
            assert_resume(&launch, &two.second, &agent.launch);
            assert_started_on(&launch, [OPUS, "max"]);
            let _proof = verified_claude(&core, &agent.terminal(2), &launch, true).await;
            assert_account(ok(&pressed.await.unwrap()), &two.second);
        } else {
            let refused = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
            assert_eq!(refused["error"]["code"], "no_account", "{refused}");
            let candidates = refused["error"]["details"]["candidates"].as_array();
            // The table's own rows stand beside it as not requested.
            let asked = candidates.unwrap().iter().find(|candidate| {
                candidate["account_id"] == two.second.id
                    && candidate["model"] == OPUS
                    && candidate["effort"] == "max"
            });
            let asked = asked.unwrap_or_else(|| panic!("not weighed: {refused}"));
            assert_eq!(asked["reasons"], json!(["effort_above_ceiling"]));
            assert_no_launch(&core);
        }
    }
}

/// Event: the owner edits the table while an agent that got its pair from the old one works.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_table_does_not_reach_a_session_that_goes_on() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let two = Pair::claude(&core, &mut owner, false).await;
    core.service().pty.test_queue_turn_gates();
    let response = start(&mut owner, &two.project, "worker").await;
    let started = ok(&response);
    assert_account(started, &two.first);
    let launch = last_launch(&core);
    let pair = [SONNET, "high"];
    assert_on(&core, started, &launch, pair).await;
    let mut peer = verified_claude(&core, &started["terminal"], &launch, false).await;
    idle(&core, &mut peer, &started["terminal"], &launch).await;
    policy(&core, |policy| {
        policy["kinds"]["implementation"] =
            json!([{"client":CLAUDE, "model":OPUS, "tier":4, "effort":"high"}]);
    });
    assert_unlisted(&core, &two.project, pair);
    approve_claude_copy(&core, &two.project, &[&two.second]);
    two.first.reading(&core, 100, now() + HOUR);
    check_gates(&core, &two.project);
    let moved = last_launch(&core);
    assert_resume(&moved, &two.second, &launch);
    assert_started_on(&moved, pair);
    let terminal = json!({"id":started["terminal"]["id"], "generation":2});
    let _proof = verified_claude(&core, &terminal, &moved, true).await;
    wait("the move to settle", || {
        (move_states(&core, &terminal) == ["done"]).then_some(())
    })
    .await;
    assert_saved(&core, started, [CLAUDE, SONNET, "high"]).await;
    assert_no_launch(&core);
}

/// An agent started on Opus at `medium` that works in Codex for now, idle there: its account and
/// the second Claude account are used up.
struct InCodex {
    project: String,
    second: Account,
    codex: Account,
    launches: mpsc::Receiver<Launch>,
    agent: Named,
}

const OWN: [&str; 2] = [OPUS, "medium"];

impl InCodex {
    async fn start(core: &Core, owner: &mut Client) -> Self {
        let launches = fake_codex(core);
        pack_git(core, true);
        let two = Pair::claude(core, owner, false).await;
        let codex = Account::register(core, owner, "codex", AccountClient::Codex, false).await;
        codex.catalogue(&[SOL]);
        codex.reading(core, 20, now() + HOUR);
        let primary = [(&two.first, None), (&two.second, None), (&codex, None)];
        plan(core, &two.project, &primary, &[], true);
        assert_unlisted(core, &two.project, OWN);
        let agent = Named::start(core, owner, &two.project, &two.first, OWN).await;
        two.second.reading(core, 100, now() + HOUR);
        agent.at_the_gate(core, &two.project, &two.first);
        let away = launches
            .recv_timeout(BOUND)
            .expect("the agent goes on in Codex");
        assert_model(&away, SOL);
        write_codex_turn(&codex, &away);
        let this = Self {
            project: two.project,
            second: two.second,
            codex,
            launches,
            agent,
        };
        this.idle(core, owner, 2, &away, false).await;
        assert_saved(core, &this.agent.started, ["codex", SOL, "high"]).await;
        this
    }

    /// This Codex generation is verified, and its turn is over.
    async fn idle(
        &self,
        core: &Core,
        owner: &mut Client,
        generation: u64,
        launch: &Launch,
        resume: bool,
    ) {
        let terminal = self.agent.terminal(generation);
        prove_codex(core, &terminal, launch, resume).await;
        wait("the Codex session can be read", || {
            (adapter(core, &terminal)?["binding"]["session"]["resumable"] == true).then_some(())
        })
        .await;
        codex_notify(owner, &terminal, &launch.session).await;
    }

    /// Codex is used up, and the second Claude account has room now.
    fn at_the_gate(&self, core: &Core) {
        self.second.reading(core, 20, now() + HOUR);
        self.agent.at_the_gate(core, &self.project, &self.codex);
    }
}

/// Event: the agent works in Codex for a while, a second Claude account brings its own model back,
/// and then the Codex account resets. Neither pair of the agent belongs there, so it stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_on_its_own_model_does_not_return_to_a_client_of_another_one() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let away = InCodex::start(&core, &mut owner).await;
    away.at_the_gate(&core);
    let back = last_launch(&core);
    assert_home(&back, &away.second);
    assert_started_on(&back, OWN);
    let terminal = away.agent.terminal(3);
    let mut peer = verified_claude(&core, &terminal, &back, false).await;
    assert_saved(&core, &away.agent.started, [CLAUDE, OPUS, "medium"]).await;
    idle(&core, &mut peer, &terminal, &back).await;

    let chance = || adapter(&core, &away.agent.terminal(2)).unwrap()["failback_plan"].clone();
    window_ends(&core, &away.codex, &away.agent.started, 2);
    assert!(chance().is_object());
    let until = Instant::now() + BOUND;
    // The check runs to its end here, so a return would have started its client by then.
    while !chance().is_null() {
        assert!(Instant::now() < until, "the return was not weighed");
        let service = core.service();
        let scope = GateScope::Project(away.project.clone());
        tokio::task::spawn_blocking(move || service.pty.test_enforce_gate_scope(&service, scope))
            .await
            .unwrap();
    }
    assert!(terminal_generation(&core, &terminal, 3).is_some());
    assert!(
        away.launches
            .recv_timeout(Duration::from_millis(500))
            .is_err()
    );
    assert_saved(&core, &away.agent.started, [CLAUDE, OPUS, "medium"]).await;
    assert_no_launch(&core);
}

/// Event: the account chosen for the agent fills up between the choice and the launch, so the
/// replacement never starts, and a person starts the agent again where it was. At its next limit
/// the agent still gets its own model back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replacement_that_never_started_does_not_hide_the_agents_own_pair() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let away = InCodex::start(&core, &mut owner).await;
    let id = away.agent.started["terminal"]["id"].as_str().unwrap();
    let last = || -> (i64, Option<String>, bool) {
        core.db()
            .query_row(
                "SELECT n, end_reason, launch IS NULL FROM generations
                 WHERE terminal_id = ?1 ORDER BY n DESC LIMIT 1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap()
    };
    let service = core.service();
    let launch_lock = service.before_launch(&away.second.id);
    {
        let hold = launch_lock.lock().unwrap();
        away.at_the_gate(&core);
        wait_blocking("the replacement's spawn intent", || last().0 == 3);
        away.second.reading(&core, 100, now() + HOUR);
        drop(hold);
    }
    // The terminal's last generation is one that never ran, and the role keeps its pair.
    let refused = (3, Some("spawn_failed".into()), true);
    wait("the refused replacement", || {
        (last() == refused).then_some(())
    })
    .await;
    assert_no_launch(&core);
    assert_eq!(
        saved_pair(&core, &away.agent.started),
        ["codex", SOL, "high"]
    );

    away.codex.reading(&core, 20, now() + HOUR);
    let args = json!({"role_id":away.agent.started["role"]["id"], "expect_generation":3,
        "grace_ms":0, "session":"resume", "account_id":away.codex.id});
    let response = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    ok(&response);
    let again = away.launches.recv_timeout(BOUND).unwrap();
    away.idle(&core, &mut owner, 4, &again, true).await;
    away.at_the_gate(&core);
    let back = last_launch(&core);
    assert_home(&back, &away.second);
    assert_started_on(&back, OWN);
    let _proof = verified_claude(&core, &away.agent.terminal(5), &back, false).await;
    assert_saved(&core, &away.agent.started, [CLAUDE, OPUS, "medium"]).await;
    assert_no_launch(&core);
}

/// Event: a person confirms a replacement whose stored effort is `ultracode`. It counts as `max`
/// when it is weighed again: over the owner's ceiling the start is refused with the reason, and
/// within it the client gets the effort as it was stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_confirmed_replacement_at_ultracode_counts_as_max_for_the_ceiling() {
    for allowed in [true, false] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        pack_git(&core, true);
        let mut owner = core.owner().await;
        let two = Pair::claude(&core, &mut owner, false).await;
        // Nothing moves on its own here: the press does it.
        let accounts = [(&two.first, None), (&two.second, None)];
        plan(&core, &two.project, &accounts, &[], false);
        if allowed {
            policy(&core, |policy| {
                policy["owner"]["effort_ceiling"] = json!("max");
            });
        }
        let own = [OPUS, "high"];
        let agent = Named::start(&core, &mut owner, &two.project, &two.first, own).await;
        two.first.reading(&core, 100, now() + HOUR);
        let args = json!({"role_id":agent.started["role"]["id"], "expect_generation":1,
            "grace_ms":0, "session":"new", "by_plan":true, "model":OPUS,
            "handover":{"note":"skip", "confirm":true}});
        let response = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
        let handover = ok(&response)["handover"].clone();
        assert_eq!(handover["phase"], "confirming", "{response}");
        // The admission stores the picker's level, so the case writes this one itself.
        let changed = core
            .db()
            .execute(
                "UPDATE role_handovers SET request = json_set(request, '$.to.effort', 'ultracode')
                 WHERE id = ?1 AND json_extract(request, '$.to.model') = ?2",
                params![handover["id"].as_str(), OPUS],
            )
            .unwrap();
        assert_eq!(changed, 1);

        let confirm = json!({"role_id":agent.started["role"]["id"], "handover_id":handover["id"],
            "action":"start", "pack_sha256":handover["pack_sha256"]});
        let id = Uuid::now_v7();
        if allowed {
            let confirming =
                tokio::spawn(
                    async move { owner.mutation("agent.handover_confirm", confirm, id).await },
                );
            let launch = last_launch(&core);
            assert_home(&launch, &two.second);
            assert_started_on(&launch, [OPUS, "ultracode"]);
            let _proof = verified_claude(&core, &agent.terminal(2), &launch, false).await;
            ok(&confirming.await.unwrap());
        } else {
            let refused = owner.mutation("agent.handover_confirm", confirm, id).await;
            assert_eq!(refused["error"]["code"], "no_account", "{refused}");
            let candidates = refused["error"]["details"]["candidates"].as_array();
            let asked = candidates.unwrap().iter().find(|candidate| {
                candidate["account_id"] == two.second.id
                    && candidate["model"] == OPUS
                    && candidate["effort"] == "max"
            });
            let asked = asked.unwrap_or_else(|| panic!("not weighed: {refused}"));
            assert_eq!(asked["reasons"], json!(["effort_above_ceiling"]));
            assert_no_launch(&core);
        }
    }
}
