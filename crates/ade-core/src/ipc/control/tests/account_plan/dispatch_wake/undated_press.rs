use super::*;

async fn resume_on_the_shown_account(
    team: &mut Team,
    role: &Value,
    account: &Account,
    launches: &mpsc::Receiver<Launch>,
) -> (Value, Launch) {
    let mut args = stop(role);
    args["session"] = json!("resume");
    args["expect_account_id"] = json!(account.id);
    let mut response = team
        .owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    let offer = &response["error"]["details"]["confirm_unknown_limit"];
    if let Some(offer_id) = offer["offer_id"].as_str() {
        assert_eq!(offer["may_charge_extra"], false, "{response}");
        assert!(launches.try_recv().is_err(), "the offer started the agent");
        args["confirm_unknown_limit"] = json!({
            "offer_id": offer_id,
            "confirm_extra_charge": false,
        });
        response = team
            .owner
            .mutation("agent.relaunch", args, Uuid::now_v7())
            .await;
    } else if let Some(read_at) =
        response["error"]["details"]["confirm_full_limit"]["read_at"].as_str()
    {
        let details = &response["error"]["details"];
        assert_eq!(details["reason"], "vendor_limit_reached", "{response}");
        assert_eq!(details["account_id"], account.id, "{response}");
        assert_ne!(details["confirm_full_limit"]["may_charge_extra"], true);
        assert!(launches.try_recv().is_err(), "the offer started the agent");
        args["confirm_full_limit"] = json!({"read_at":read_at,"confirm_extra_charge":false});
        response = team
            .owner
            .mutation("agent.relaunch", args, Uuid::now_v7())
            .await;
    }
    (ok(&response).clone(), launches.recv_timeout(BOUND).unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pressed_resume_keeps_letters_held_at_an_undated_limit() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    core.service().pty.test_queue_turn_gates();
    let launches = fake_codex(&core);
    let mut team = Team::start(&core).await;
    let (account, worker, first) = team.codex(&core, &launches).await;
    fs::write(account.home.join(TELLS_NO_LIMITS), "").unwrap();
    codex_reaches_limit(&core, &account, &worker, &first).await;
    core.db()
        .execute(
            "DELETE FROM account_readings WHERE account_id = ?1",
            [&account.id],
        )
        .unwrap();
    let assignment = team.assignment(&worker, "Wait for fresh quota").await;
    ok(&dispatch(&mut team.owner, assignment).await);
    assert_one_letter(&core, &worker);

    let (waiting, resumed) =
        resume_on_the_shown_account(&mut team, &worker, &account, &launches).await;
    assert_eq!(resumed.session, first.session);
    assert_eq!(
        resumed.args.last(),
        Some(&first.session),
        "a pressed resume delivered the queued letter at an undated stop"
    );
    assert!(waiting["unread_dispatch_after_reset"].is_object());
    assert!(waiting["unread_dispatch_after_reset"]["at"].is_null());
    assert_one_letter(&core, &waiting);

    fs::remove_file(account.home.join(TELLS_NO_LIMITS)).unwrap();
    let room = core
        .service()
        .read_account_limits(&account.id)
        .unwrap()
        .reading
        .unwrap();
    assert_eq!(room.verdict, crate::wire::accounts::LimitVerdict::Room);
    let (_, delivered) =
        resume_on_the_shown_account(&mut team, &waiting, &account, &launches).await;
    assert_eq!(delivered.session, first.session);
    assert!(delivered.args.last().unwrap().contains("ade mail inbox"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_limit_tab_names_the_active_wait_and_only_a_proved_reset() {
    for dated in [true, false] {
        let core = Core::start_fixture(
            FakeContainment::Cgroup,
            "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
        );
        core.service().pty.test_queue_turn_gates();
        let launches = fake_codex(&core);
        let mut team = Team::start(&core).await;
        let (account, worker, first) = team.codex(&core, &launches).await;
        codex_reaches_limit(&core, &account, &worker, &first).await;
        let reset = now() / 1_000 + 3_600;
        if dated {
            let reply = json!({"rateLimits":{
                "limitId":"codex",
                "primary":{"usedPercent":100,"windowDurationMins":300,"resetsAt":reset},
                "rateLimitReachedType":"primary",
                "credits":{"hasCredits":false,"unlimited":false,"balance":"0"}
            }});
            fs::write(account.home.join(CODEX_LIMIT_ANSWER), reply.to_string()).unwrap();
        } else {
            fs::write(account.home.join(TELLS_NO_LIMITS), "").unwrap();
        }
        core.db()
            .execute(
                "DELETE FROM account_readings WHERE account_id = ?1",
                [&account.id],
            )
            .unwrap();
        let assignment = team
            .assignment(&worker, "Leave a letter at the limit")
            .await;
        ok(&dispatch(&mut team.owner, assignment).await);
        let (waiting, launch) =
            resume_on_the_shown_account(&mut team, &worker, &account, &launches).await;
        assert_eq!(launch.args.last(), Some(&first.session));
        assert_one_letter(&core, &waiting);

        let result = team
            .owner
            .req("terminal.list", json!({"project_id":team.project}))
            .await;
        let tab = ok(&result)["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tab| tab["id"] == waiting["terminal"]["id"])
            .unwrap();
        assert_eq!(tab["waits"]["reason"], "limit");
        assert!(
            tab["waits"]["id"]
                .as_str()
                .is_some_and(|id| id.starts_with("limit_dispatch:")),
            "the persisted tab must show the hold on the queued letter"
        );
        let expected = if dated {
            json!(timestamp(reset * 1_000))
        } else {
            Value::Null
        };
        assert_eq!(waiting["unread_dispatch_after_reset"]["at"], expected);
        assert_eq!(tab["agent"]["limit"]["resets_at"], expected);
        assert!(tab["cut_turn_reset_at"].is_null());
    }
}
