//! An agent stands at a limit on an account where a model has used up its own week (ADE-881).
use super::super::model_window::{FABLE, OPUS, fable_week, start_on};
use super::*;

/// Fable's week is full, and so is the five-hour window.
fn both_full(core: &Core, account: &Account, five_hour: i64, week: i64) {
    let window = |name: &str, reset: i64, minutes: u32| {
        json!({"name": name, "used_percent": 100, "resets_at": timestamp(reset),
               "window_minutes": minutes, "reached": true})
    };
    let mut fable = window("seven_day_scoped.1", week, 10_080);
    fable["model"] = json!("Fable");
    let at = now();
    let reading = json!({"source": "claude_usage_control", "read_at": timestamp(at),
        "verdict": "full", "windows": [window("five_hour", five_hour, 300), fable]});
    let changed = core.db().execute(
        "UPDATE account_readings SET reading = ?2, read_at = ?3 WHERE account_id = ?1",
        params![account.id, reading.to_string(), at],
    );
    assert_eq!(changed.unwrap(), 1);
}

/// Event: an Opus and a Fable agent stand at the five hours of one account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_waits_for_the_reset_of_its_own_model() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let opus = Role::limited(&core, &mut owner, &pair, "opus").await;
    let fable = Role::limited(&core, &mut owner, &pair, "fable").await;
    let (session, week) = (now() + 60 * MINUTE, now() + 48 * 60 * MINUTE);
    under_lock(&core, || {
        for (role, model) in [(&opus, "claude-opus-5-5"), (&fable, "claude-fable-5-2")] {
            let named = "UPDATE roles SET model = ?1 WHERE id = ?2";
            let changed = core.db().execute(named, params![model, role.id.as_str()]);
            assert_eq!(changed.unwrap(), 1);
        }
        both_full(&core, &pair.first, session, week);
    });
    wait("the resets that the agents wait for", || {
        (awaited(&core, &opus)? == (session, false) && awaited(&core, &fable)? == (week, false))
            .then_some(())
    })
    .await;
}

/// Event: the session goes on and its status line tells the numbers of all models. It has no window
/// of a single one, so a used-up week of one stays, with the time at which it was read.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_status_line_leaves_the_used_up_week_of_a_model() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let mut role = Role::limited(&core, &mut owner, &pair, "worker").await;
    let (session, week) = (now() + 60 * MINUTE, now() + 48 * 60 * MINUTE);
    under_lock(&core, || both_full(&core, &pair.first, session, week));
    let before = stored(&core, &pair.first);
    resumed::used_up(&core, &mut role, session).await;
    let told = wait("the numbers of the status line", || {
        let reading = stored(&core, &pair.first);
        (reading["source"] == "claude_statusline").then_some(reading)
    })
    .await;
    let windows = told["windows"].as_array().unwrap();
    let kept = windows.iter().find(|one| one["model"] == "Fable");
    let kept = kept.unwrap_or_else(|| panic!("Fable's week is gone: {told}"));
    assert_eq!(kept["read_at"], before["read_at"], "{told}");
    assert_eq!(kept["resets_at"], json!(timestamp(week)), "{told}");
    let session = windows.iter().find(|one| one["name"] == "five_hour");
    assert!(session.unwrap().get("read_at").is_none(), "{told}");
}

/// Event: the vendor resets the week of the model ahead of time. The status line has no such window,
/// so the core still keeps the old number. It asks once before it refuses.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_used_up_week_that_was_only_kept_is_asked_about_before_a_refusal() {
    // It never asks Claude Code without a session there (usage.md 2.2).
    if !has_a_probe() {
        return;
    }
    let (core, vendor, mut owner, pair) = fixture().await;
    // The answer at the registration would count for a minute.
    core.service().accounts.proofs.age(2 * MINUTE);
    vendor.says(20, now() + 60 * MINUTE);
    *vendor.seven_day.lock().unwrap() = Some((30, now() + 72 * 60 * MINUTE));
    let (week, read) = (now() + 48 * 60 * MINUTE, now() - 30 * MINUTE);
    under_lock(&core, || {
        fable_week(&core, &pair.first, (100, week), Some(read));
    });
    let account = Some(&pair.first);
    let started = start_on(&mut owner, &pair.project, "worker", Some(FABLE), account).await;
    // The question first, then its answer, then the start: a red names the part that failed.
    let after = stored(&core, &pair.first);
    let seen = format!("asked {}, stored {after}, {started}", vendor.asked());
    assert_eq!(vendor.asked(), 1, "{seen}");
    // The answer shows the weeks of single models, so the kept one is over.
    let mut windows = after["windows"].as_array().unwrap().iter();
    assert!(windows.all(|window| window["model"].is_null()), "{seen}");
    assert_account(ok(&started), &pair.first);
    assert_home(&last_launch(&core), &pair.first);
}

/// The status line of a session: the model it runs on, and the session's numbers where it has some.
async fn tells(
    peer: &mut Client,
    terminal: &Value,
    launch: &Launch,
    (model, limits): (&str, Option<Value>),
) {
    let mut line = json!({"session_id": launch.session, "model": {"id": model}});
    if let Some(limits) = limits {
        line["prompt_id"] = json!("fixture-after-a-turn");
        line["rate_limits"] = limits;
    }
    peer.send(&json!({"t": "ntf", "op": "adapter.report", "args": {
        "terminal_id": terminal["id"], "generation": terminal["generation"],
        "source": "claude_statusline", "event": null, "payload": line, "truncated": false,
        "payload_bytes": line.to_string().len()}}))
        .await;
}

/// The core tells every window that these single models' weeks count for the agent.
async fn window_shows(events: &mut Client, terminal: &Value, models: &Value) {
    let told = async {
        loop {
            let event = events.read().await;
            let tab = &event["data"]["terminal"];
            if event["name"] == "terminal.updated"
                && tab["id"] == terminal["id"]
                && tab["limit_models"] == *models
            {
                return;
            }
        }
    };
    let told = tokio::time::timeout(BOUND, told).await;
    assert!(told.is_ok(), "waiting for a tab with {models}");
}

/// Event: a person starts an agent on Opus and changes its model inside the session. The header
/// goes by the weeks that the core names with the tab.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tab_names_the_models_whose_weeks_count_for_its_agent() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    under_lock(&core, || {
        fable_week(&core, &pair.first, (50, now() + 48 * 60 * MINUTE), None);
    });
    let account = Some(&pair.first);
    let started = start_on(&mut owner, &pair.project, "worker", Some(OPUS), account).await;
    let tab = ok(&started)["terminal"].clone();
    assert!(tab["limit_models"].is_null(), "{tab}");
    let launch = last_launch(&core);
    let mut peer = verified_claude(&core, &tab, &launch, false).await;
    let (mut events, _) = core.hello(core.owner_pid, None, FEATURES).await;
    ok(&events
        .req("events.subscribe", json!({"topics": ["terminals"]}))
        .await);

    let (fable, none) = (json!(["Fable"]), Value::Null);
    tells(&mut peer, &tab, &launch, (FABLE, None)).await;
    window_shows(&mut events, &tab, &fable).await;
    tells(&mut peer, &tab, &launch, (OPUS, None)).await;
    window_shows(&mut events, &tab, &none).await;
    tells(&mut peer, &tab, &launch, (FABLE, None)).await;
    window_shows(&mut events, &tab, &fable).await;
    // Nobody lists this one, so the agent counts as on the model of its launch.
    tells(&mut peer, &tab, &launch, ("my-own-model", None)).await;
    window_shows(&mut events, &tab, &none).await;

    // The next reading has no week of a single model any more.
    tells(&mut peer, &tab, &launch, (FABLE, None)).await;
    window_shows(&mut events, &tab, &fable).await;
    let reset = (now() + 60 * MINUTE) / 1000;
    let limits = json!({"five_hour": {"used_percentage": 20, "resets_at": reset}});
    tells(&mut peer, &tab, &launch, (FABLE, Some(limits))).await;
    window_shows(&mut events, &tab, &none).await;
}

/// Event: a person switched an Opus agent to Fable inside its session, and Fable's used-up week
/// stopped it. Its next start runs on Opus, for which the account has room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn probe_an_opus_role_does_not_await_the_week_that_stopped_its_session() {
    let (core, _vendor, mut owner, pair) = fixture().await;
    let role = Role::limited(&core, &mut owner, &pair, "worker").await;
    let week = (now() / 1000) * 1000 + 48 * 60 * MINUTE;
    under_lock(&core, || {
        let db = core.db();
        let named = "UPDATE roles SET model = ?1 WHERE id = ?2";
        assert_eq!(
            db.execute(named, params![OPUS, role.id.as_str()]).unwrap(),
            1
        );
        let told = "UPDATE generations SET launch =
            json_set(launch, '$.adapter.binding.limit.resets_at', ?2, '$.adapter.told_model', ?3)
            WHERE terminal_id = ?1";
        let values = params![role.terminal["id"].as_str(), timestamp(week), FABLE];
        assert_eq!(db.execute(told, values).unwrap(), 1);
        fable_week(&core, &pair.first, (100, week), None);
    });
    two_looks(&core).await;
    let awaited = awaited(&core, &role);
    assert_ne!(
        awaited,
        Some((week, false)),
        "the Opus role awaits Fable's week"
    );
}
