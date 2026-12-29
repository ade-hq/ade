//! What a page learns of slowing down near a limit (pick.md, "Decision history"): why the agent
//! runs on another account, and why the plan names none for a press.
use super::{
    choice::{Working, nearly_used},
    who_chose::{QUICK_RECOVERY, shown, verified},
    *,
};

const HOUR: i64 = 3_600_000;

/// The account that the plan would have taken, nearly used up until `until`.
fn slowed(account: &Account, percent: u8, until: i64) -> Value {
    json!({
        "account_id":account.id, "reason":"no_room", "window":"five_hour",
        "used_percent":f64::from(percent), "until":timestamp(until),
    })
}

/// `why`: the reason for this account and not another one, or `None` when the answer has none.
fn assert_active(shown: &Value, account: &Account, by: &str, why: Option<&Value>) {
    let mut expected = json!({"account_id":account.id, "client":account.client, "chosen_by":by});
    if let Some(why) = why {
        expected["slowed_from"] = why.clone();
    }
    assert_eq!(shown["active"], expected, "{shown}");
}

/// Event: an agent starts on the second account because the first is nearly used up. The machine
/// restarts, and the person asks why it runs there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_past_a_slowed_account_keeps_its_reason_over_a_restart() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        QUICK_RECOVERY,
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let until = now() + HOUR;
    nearly_used(&core, &pair.first, 98, until);
    let why = slowed(&pair.first, 98, until);
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.second).await;
    let answer = shown(&core, &pair, &role.started).await;
    assert_active(&answer, &pair.second, "plan", Some(&why));

    reboot_policy(&mut owner, &role.started).await;
    let Working {
        started,
        launch,
        peer,
    } = role;
    drop((peer, owner));
    core.restart();
    let resumed = last_launch(&core);
    assert_resume(&resumed, &pair.second, &launch);
    let current = json!({"id":started["terminal"]["id"], "generation":2});
    let _proof = verified_claude(&core, &current, &resumed, true).await;
    let mut owner = core.owner().await;
    wait_recovery(&mut owner, &pair.project, &started, "recovered").await;
    let answer = shown(&core, &pair, &started).await;
    assert_active(&answer, &pair.second, "plan", Some(&why));
}

/// Event: the agent runs past a slowed account, and then it is started again on the same one for
/// another reason: the plan now names it first, or the person does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_newer_reason_for_the_same_account_takes_the_place_of_the_slowdown() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (first, second) = (&pair.first, &pair.second);
    let until = now() + HOUR;
    nearly_used(&core, first, 98, until);
    let role = Working::start(&core, &mut owner, &pair.project, None, second).await;
    let answer = shown(&core, &pair, &role.started).await;
    let why = slowed(first, 98, until);
    assert_active(&answer, second, "plan", Some(&why));

    plan(
        &core,
        &pair.project,
        &[(second, None), (first, None)],
        &[],
        true,
    );
    let response = role.relaunch(&mut owner, 1, json!({})).await;
    assert_account(ok(&response), second);
    let _current = verified(&core, &role, 2, false).await;
    let answer = shown(&core, &pair, &role.started).await;
    assert_active(&answer, second, "plan", None);

    plan(
        &core,
        &pair.project,
        &[(first, None), (second, None)],
        &[],
        true,
    );
    let response = role.relaunch(&mut owner, 2, json!({})).await;
    assert_account(ok(&response), second);
    let _current = verified(&core, &role, 3, false).await;
    let answer = shown(&core, &pair, &role.started).await;
    assert_active(&answer, second, "plan", Some(&why));

    let named = json!({"account_id":second.id});
    let response = role.relaunch(&mut owner, 3, named).await;
    assert_account(ok(&response), second);
    let _current = verified(&core, &role, 4, false).await;
    let answer = shown(&core, &pair, &role.started).await;
    assert_active(&answer, second, "person", None);
}

/// Event: every account is nearly used up, and the person looks at the agent's tab, at its two
/// restarts and at the form of a new agent. Then the limits are reached, which is another reason.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_preview_without_an_account_says_that_slowing_down_is_why() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    set_project_threshold(&core, &pair.project, 100);
    let (first, second) = (&pair.first, &pair.second);
    let role = Working::start(&core, &mut owner, &pair.project, None, first).await;
    let (project, id) = (&pair.project, &role.started["role"]["id"]);
    let (until, later) = (now() + HOUR, now() + 2 * HOUR);
    // The agent's own account is no answer to where it could go.
    let asked = [
        (json!({"project_id":project, "target":"new_agent"}), first),
        (
            json!({"project_id":project, "role_id":id, "session":"new"}),
            first,
        ),
        (
            json!({"project_id":project, "role_id":id, "session":"resume"}),
            second,
        ),
        (json!({"project_id":project, "role_id":id}), second),
    ];
    let mut window = directory_test_picker(&core).await;
    for (args, _) in &asked {
        let response = window.req("account.plan.preview", args.clone()).await;
        let answer = ok(&response);
        assert!(!answer["next"].is_null(), "{args}: {answer}");
        assert!(answer.get("slowed_from").is_none(), "{args}: {answer}");
    }

    nearly_used(&core, first, 98, until);
    nearly_used(&core, second, 99, later);
    for (args, account) in &asked {
        let response = window.req("account.plan.preview", args.clone()).await;
        let answer = ok(&response);
        assert!(answer["next"].is_null(), "{args}: {answer}");
        let why = if account.id == first.id {
            slowed(first, 98, until)
        } else {
            slowed(second, 99, later)
        };
        assert_eq!(answer["slowed_from"], why, "{args}: {answer}");
    }

    first.reading(&core, 100, until);
    second.reading(&core, 100, later);
    for (args, _) in &asked {
        let response = window.req("account.plan.preview", args.clone()).await;
        let answer = ok(&response);
        assert!(answer["next"].is_null(), "{args}: {answer}");
        assert!(answer.get("slowed_from").is_none(), "{args}: {answer}");
    }
    assert_no_launch(&core);
}

fn pace_file(core: &Core) -> PathBuf {
    core.service()
        .platform
        .paths
        .dirs()
        .config
        .join("account-pace.json")
}

fn add_claude_week_reading(core: &Core, account: &Account, week: i64) {
    core.db()
        .execute(
            "UPDATE account_readings SET reading = json_insert(reading, '$.windows[#]', json(?2))
             WHERE account_id = ?1",
            params![
                account.id,
                json!({"name":"seven_day", "used_percent":40, "reached":false,
                       "window_minutes":10_080, "resets_at":timestamp(week)})
                .to_string()
            ],
        )
        .unwrap();
}

/// A stored full choice at a future weekly reset. The five-hour window is still current.
fn mark_claude_full(core: &Core, account: &Account, until: i64) {
    let path = pace_file(core);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        path,
        json!({account.id.clone(): {
            "pace": "full", "window": "seven_day",
            "until": timestamp(until), "set_at": timestamp(now()),
        }})
        .to_string(),
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_pace_is_used_by_limits_and_the_next_pick_but_never_lifts_a_vendor_stop() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    set_project_threshold(&core, &pair.project, 100);
    let (first, second) = (&pair.first, &pair.second);
    let (short, week) = (now() + HOUR, now() + 72 * HOUR);
    nearly_used(&core, first, 99, short);
    add_claude_week_reading(&core, first, week);

    let mut picker = directory_test_picker(&core).await;
    let args = json!({"project_id":pair.project, "target":"new_agent"});
    let next = |reply: &Value| ok(reply)["next"]["account_id"].clone();
    let before = picker.req("account.plan.preview", args.clone()).await;
    assert_eq!(next(&before), second.id);
    mark_claude_full(&core, first, week);
    let limits = owner.req("usage.limits", json!({})).await;
    let shown = ok(&limits)["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["account_id"] == first.id)
        .unwrap();
    assert_eq!(shown["pace"]["mode"], "full", "{shown}");
    assert_eq!(shown["pace"]["until"], timestamp(week));
    assert_eq!(shown["pace"]["reasons"], json!([]));
    let full = picker.req("account.plan.preview", args.clone()).await;
    assert_eq!(next(&full), first.id, "{full}");

    // A retained move-bound verdict cannot qualify an incomplete full-pace reading.
    core.db()
        .execute(
            "UPDATE account_readings SET reading=json_set(reading, '$.incomplete', json('true'))
             WHERE account_id=?1",
            [&first.id],
        )
        .unwrap();
    let incomplete = picker.req("account.plan.preview", args.clone()).await;
    assert_eq!(next(&incomplete), second.id, "{incomplete}");

    // A fresh reading with the same weekly reset still says the vendor is at its limit.
    core.db()
        .execute(
            "UPDATE account_readings SET reading=json_set(reading,
                '$.incomplete', json('false'),
                '$.windows[0].used_percent', 100, '$.windows[0].reached', json('true'))
             WHERE account_id=?1",
            [&first.id],
        )
        .unwrap();
    let stopped = picker.req("account.plan.preview", args).await;
    assert_eq!(next(&stopped), second.id, "{stopped}");
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_preview_drops_a_slowdown_that_ended_before_its_recorded_reset() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let until = now() + HOUR;
    nearly_used(&core, &pair.first, 98, until);
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.second).await;
    let why = slowed(&pair.first, 98, until);
    assert_active(
        &shown(&core, &pair, &role.started).await,
        &pair.second,
        "plan",
        Some(&why),
    );

    pair.first.reading(&core, 40, until);
    assert_active(
        &shown(&core, &pair, &role.started).await,
        &pair.second,
        "plan",
        None,
    );
    role.assert_untouched(&core, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pace_set_by_value_keeps_its_week_over_a_restart() {
    let mut core = Core::start(FakeContainment::Cgroup);
    let week = (now() / 1000 + 72 * 3600) * 1000;
    let launches = fake_codex_with_limit_reply(
        &core,
        "0.177.0",
        |_, _| {},
        |_, _| {},
        move || {
            json!({"rateLimits":{"limitId":"codex",
                "primary":{"usedPercent":20,"windowDurationMins":300,"resetsAt":week/1000-71*3600},
                "secondary":{"usedPercent":40,"windowDurationMins":10080,"resetsAt":week/1000}
            }})
        },
    );
    let mut owner = core.owner().await;
    let account = Account::register(&core, &mut owner, "weekly", AccountClient::Codex, false).await;
    let auth = owner
        .req("account.check_sign_in", json!({"account_id":account.id}))
        .await;
    assert_eq!(ok(&auth)["account"]["sign_in"]["state"], "signed_in");
    let features: Vec<_> = FEATURES.iter().copied().chain(["account_pace"]).collect();
    let (mut pace, welcome) = core.hello(core.owner_pid, None, &features).await;
    let full = json!({"account_id":account.id,"pace":"full"});
    let saved = pace.req("account.pace.set", full.clone()).await;
    assert_eq!(ok(&saved)["pace"], "full", "{saved}");
    assert_eq!(ok(&saved)["until"], timestamp(week));
    assert!(
        welcome["features"]
            .as_array()
            .unwrap()
            .contains(&json!("account_pace"))
    );
    let bytes = fs::read(pace_file(&core)).unwrap();
    let repeated = pace.req("account.pace.set", full).await;
    assert_eq!(ok(&repeated), ok(&saved));
    assert_eq!(fs::read(pace_file(&core)).unwrap(), bytes);
    let old = owner
        .req(
            "account.pace.set",
            json!({"account_id":account.id,"pace":"slowed"}),
        )
        .await;
    assert_eq!(old["error"]["code"], "unknown_op", "{old}");
    assert!(launches.try_recv().is_err());

    drop((pace, owner));
    core.restart();
    let mut owner = core.owner().await;
    let limits = owner.req("usage.limits", json!({})).await;
    let row = ok(&limits)["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["account_id"] == account.id)
        .unwrap();
    assert_eq!(row["pace"]["until"], timestamp(week));
    let (mut pace, _) = core.hello(core.owner_pid, None, &features).await;
    let slow = pace
        .req(
            "account.pace.set",
            json!({"account_id":account.id,"pace":"slowed"}),
        )
        .await;
    assert_eq!(ok(&slow), &json!({"pace":"slowed"}));
    let entries: Value = serde_json::from_slice(&fs::read(pace_file(&core)).unwrap()).unwrap();
    assert!(entries.get(&account.id).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_qualified_week_shift_removes_the_mark_across_incomplete_reads() {
    let mut core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let codex = fake_codex(&core);
    let account =
        Account::register(&core, &mut owner, "shifted", AccountClient::Codex, false).await;
    let at = now();
    let spell = |reset: Option<i64>, incomplete, stamp| {
        serde_json::from_value::<crate::wire::accounts::AccountLimitReading>(json!({
            "source":"codex_app_server", "read_at":timestamp(stamp), "verdict":"room",
            "incomplete":incomplete, "windows":[{
                "name":"codex.secondary", "window_minutes":10080, "used_percent":30,
                "reached":false, "resets_at":reset.map(timestamp),
            }]
        }))
        .unwrap()
    };
    let end = at + 72 * HOUR;
    let path = pace_file(&core);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        json!({account.id.clone(): {
            "pace":"full", "window":"codex.secondary",
            "until":timestamp(end), "set_at":timestamp(at),
        }})
        .to_string(),
    )
    .unwrap();

    let accept = |reading, stamp| {
        let handle = core.service().store_handle().unwrap();
        let mut store = handle.lock().unwrap();
        let mut row = store.account(&account.id).unwrap().unwrap();
        assert!(
            store
                .save_account_limits(&mut row, Some(reading), stamp)
                .unwrap()
        );
    };
    accept(spell(Some(end - 12 * HOUR), false, at + 1), at + 1);
    accept(spell(Some(end + 13 * HOUR), true, at + 2), at + 2);
    let entries = || serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap();
    assert!(entries().get(&account.id).is_some());
    accept(spell(Some(end + 13 * HOUR), false, at + 3), at + 3);
    assert!(entries().get(&account.id).is_none());
    accept(spell(None, true, at + 4), at + 4);
    assert!(codex.try_recv().is_err());
    drop(owner);
    core.restart();

    let mut owner = core.owner().await;
    let limits = owner.req("usage.limits", json!({})).await;
    let row = ok(&limits)["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["account_id"] == account.id)
        .unwrap();
    assert_eq!(row["pace"]["mode"], "slowed");
    assert!(row["pace"].get("until").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_pace_does_not_lift_the_project_threshold() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    set_project_threshold(&core, &pair.project, 99);
    let (first, second) = (&pair.first, &pair.second);
    let (short, week) = (now() + HOUR, now() + 72 * HOUR);
    nearly_used(&core, first, 99, short);
    add_claude_week_reading(&core, first, week);
    mark_claude_full(&core, first, week);

    let limits = owner.req("usage.limits", json!({})).await;
    let shown = ok(&limits)["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["account_id"] == first.id)
        .unwrap();
    assert_eq!(shown["pace"]["mode"], "full", "{shown}");
    assert_eq!(shown["pace"]["until"], timestamp(week));

    let mut picker = directory_test_picker(&core).await;
    let reply = picker
        .req(
            "account.plan.preview",
            json!({"project_id":pair.project, "target":"new_agent"}),
        )
        .await;
    let answer = ok(&reply);
    assert_eq!(answer["next"]["account_id"], second.id, "{answer}");
    assert!(
        answer["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| {
                row["account_id"] == first.id && row["reason"] == "project_threshold_reached"
            }),
        "{answer}"
    );
    assert_no_launch(&core);
}
