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
