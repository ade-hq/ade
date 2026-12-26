//! One model of a subscription has used up its own week (ADE-881, accounts.md 4.4): the others go on
//! there, and what adehq does with that model waits for its reset.
use super::*;

const FABLE: &str = "claude-fable-5-2";
const OPUS: &str = "claude-opus-5-5";
const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const FABLE_WEEK: &str = "seven_day_scoped.1";

/// A reading of the client's own with Fable's week beside the windows of all models. `kept`: the
/// time at which that week was read, where the rest is newer.
fn fable_week(core: &Core, account: &Account, (used, reset): (u8, i64), kept: Option<i64>) {
    let window = |name: &str, used: u8, reset: i64, minutes: u32| {
        json!({"name": name, "used_percent": used, "resets_at": timestamp(reset),
               "window_minutes": minutes, "reached": used == 100})
    };
    let mut fable = window(FABLE_WEEK, used, reset, 10_080);
    fable["model"] = json!("Fable");
    if let Some(at) = kept {
        fable["read_at"] = json!(timestamp(at));
    }
    let at = now();
    let reading = json!({
        "source": "claude_usage_control", "read_at": timestamp(at),
        "verdict": if used > 90 { "full" } else { "room" },
        "windows": [window("five_hour", 20, at + HOUR, 300),
                    window("seven_day", 30, at + 72 * HOUR, 10_080), fable],
    });
    let stored = core.db().execute(
        "UPDATE account_readings SET reading = ?2, read_at = ?3 WHERE account_id = ?1",
        params![account.id, reading.to_string(), at],
    );
    assert_eq!(stored.unwrap(), 1);
}

async fn start_on(
    owner: &mut Client,
    project: &str,
    key: &str,
    model: Option<&str>,
    account: Option<&Account>,
) -> Value {
    let mut args = json!({"project_id": project, "role": {"key": key, "title": key},
        "client": "claude_code", "cwd": {"kind": "project"}, "control": {"set": "worker"}});
    if let Some(model) = model {
        args["model"] = json!(model);
    }
    if let Some(account) = account {
        args["account_id"] = json!(account.id);
    }
    owner.mutation("agent.start", args, Uuid::now_v7()).await
}

/// Event: a person starts two agents on the account by hand.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_by_hand_is_refused_for_the_used_up_model_alone() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let reset = now() + 48 * HOUR;
    fable_week(&core, &pair.first, (100, reset), None);
    let account = Some(&pair.first);

    let refused = start_on(&mut owner, &pair.project, "fable", Some(FABLE), account).await;
    assert_eq!(refused["error"]["code"], "account_unusable", "{refused}");
    let details = &refused["error"]["details"];
    assert_eq!(details["reason"], "vendor_limit_reached", "{refused}");
    assert_eq!(details["window"], FABLE_WEEK, "{refused}");
    assert_eq!(details["model"], "Fable", "{refused}");
    assert_eq!(details["resets_at"], json!(timestamp(reset)), "{refused}");
    assert_no_launch(&core);

    let started = start_on(&mut owner, &pair.project, "opus", Some(OPUS), account).await;
    assert_account(ok(&started), &pair.first);
    let launch = last_launch(&core);
    assert_home(&launch, &pair.first);
    assert_model(&launch, OPUS);
}

/// Event: a person starts an agent and does not say on which model. The account's own settings do,
/// and where they do not, nobody can say that it is the used-up one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_without_a_model_goes_by_the_settings_and_else_is_not_held() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    fable_week(&core, &pair.first, (100, now() + 48 * HOUR), None);
    let settings = pair.first.home.join("settings.json");
    let account = Some(&pair.first);
    for (key, given) in [
        ("nothing", None),
        ("other", Some("opus")),
        ("own-name", Some("my-own-model")),
    ] {
        if let Some(model) = given {
            fs::write(&settings, json!({ "model": model }).to_string()).unwrap();
        }
        let started = start_on(&mut owner, &pair.project, key, None, account).await;
        assert_account(ok(&started), &pair.first);
        assert_home(&last_launch(&core), &pair.first);
    }
    fs::write(&settings, r#"{"model":"fable"}"#).unwrap();
    let refused = start_on(&mut owner, &pair.project, "fable", None, account).await;
    let details = &refused["error"]["details"];
    assert_eq!(details["model"], "Fable", "{refused}");
    assert_no_launch(&core);
}

/// Event: a lead starts workers by the plan, whose first account has no Fable left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_plan_leaves_the_account_only_for_the_used_up_model() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    fable_week(&core, &pair.first, (100, now() + 48 * HOUR), None);
    for (model, account) in [(OPUS, &pair.first), (FABLE, &pair.second)] {
        let started = start_on(&mut owner, &pair.project, model, Some(model), None).await;
        assert_account(ok(&started), account);
        let launch = last_launch(&core);
        assert_home(&launch, account);
        assert_model(&launch, model);
    }
}

/// Event: an Opus agent comes to the limit of its account, and the other one has no Fable left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_moves_to_an_account_where_only_another_model_is_used_up() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let account = Some(&pair.first);
    let started = start_on(&mut owner, &pair.project, "worker", Some(OPUS), account).await;
    let started = ok(&started).clone();
    let source = last_launch(&core);
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &source, false).await;
    idle(&core, &mut peer, terminal, &source).await;
    fable_week(&core, &pair.second, (100, now() + 48 * HOUR), None);
    pair.first.reading(&core, 100, now() + HOUR);
    check_gates(&core, &pair.project);
    let target = last_launch(&core);
    assert_resume(&target, &pair.second, &source);
    assert_model(&target, OPUS);
    let current = json!({"id": terminal["id"], "generation": 2});
    let _peer = verified_claude(&core, &current, &target, true).await;
    wait("the end of the move", || {
        (move_states(&core, terminal) == ["done"]).then_some(())
    })
    .await;
}

/// Event: the computer is restarted while an Opus agent works on an account without Fable. The
/// other account has no room, so only its own can bring it back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_goes_on_beside_the_used_up_week_of_another_model() {
    let mut core = Core::start_with_config(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let account = Some(&pair.first);
    let started = start_on(&mut owner, &pair.project, "worker", Some(OPUS), account).await;
    let started = ok(&started).clone();
    let source = last_launch(&core);
    let peer = verified_claude(&core, &started["terminal"], &source, false).await;
    reboot_policy(&mut owner, &started).await;
    pair.second.reading(&core, 100, now() + HOUR);
    fable_week(&core, &pair.first, (100, now() + 48 * HOUR), None);
    drop(peer);
    core.restart();
    let resumed = last_launch(&core);
    assert_resume(&resumed, &pair.first, &source);
    let terminal = json!({"id": started["terminal"]["id"], "generation": 2});
    let _proof = verified_claude(&core, &terminal, &resumed, true).await;
    let mut owner = core.owner().await;
    wait_recovery(&mut owner, &pair.project, &started, "recovered").await;
}

/// Event: the window is closed with an Opus and a Fable agent on one account and opened again after
/// Fable's week has run out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_opened_window_brings_back_the_agents_of_the_other_models() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut peers = Vec::new();
    let mut launches = Vec::new();
    for model in [OPUS, FABLE] {
        let account = Some(&pair.first);
        let started = start_on(&mut owner, &pair.project, model, Some(model), account).await;
        let terminal = ok(&started)["terminal"].clone();
        let launch = last_launch(&core);
        let mut peer = verified_claude(&core, &terminal, &launch, false).await;
        idle(&core, &mut peer, &terminal, &launch).await;
        peers.push(peer);
        launches.push(launch);
    }
    let close = owner
        .mutation("core.prepare_window_close", json!({}), Uuid::now_v7())
        .await;
    assert_eq!(ok(&close)["failures"], json!([]), "{close}");
    drop(peers);
    fable_week(&core, &pair.first, (100, now() + 48 * HOUR), None);
    core.restart();
    assert_resume(&last_launch(&core), &pair.first, &launches[0]);
    let mut owner = core.owner().await;
    let until = Instant::now() + BOUND;
    loop {
        let status = owner.req("core.status", json!({})).await;
        let summary = &ok(&status)["restore_summary"];
        let mut restored = summary.as_array().into_iter().flatten();
        if restored.any(|one| one["state"] == "waiting_limit") {
            break;
        }
        assert!(Instant::now() < until, "{summary}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_no_launch(&core);
}

/// Event: the vendor resets the week of the model ahead of time. The status line has no such window,
/// so the core still keeps the old number. It asks once before it refuses.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_used_up_week_that_was_only_kept_is_asked_about_before_a_refusal() {
    // It never asks Claude Code without a session there (usage.md 2.2).
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        return;
    }
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    fable_week(
        &core,
        &pair.first,
        (100, now() + 48 * HOUR),
        Some(now() - 30 * MINUTE),
    );
    let account = Some(&pair.first);
    let started = start_on(&mut owner, &pair.project, "worker", Some(FABLE), account).await;
    assert_account(ok(&started), &pair.first);
    assert_home(&last_launch(&core), &pair.first);
}
