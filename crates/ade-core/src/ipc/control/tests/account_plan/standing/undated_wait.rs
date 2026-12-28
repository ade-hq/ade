use super::*;

mod retry;

const HALF_HOUR: i64 = 30 * MINUTE;

async fn limited_worker(core: &Core, owner: &mut Client, pair: &Pair, key: &str) -> Role {
    let (started, launch) = core
        .launch(owner, &pair.project, &pair.first.id, key, "worker")
        .await;
    let terminal = started["terminal"].clone();
    let peer = verified_claude(core, &terminal, &launch, false).await;
    let mut role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    role.reports(
        "UserPromptSubmit",
        json!({"prompt_id":key, "prompt":"Continue the assignment"}),
    )
    .await;
    wait("the worker's submitted turn", || {
        (role.state(core) == "running").then_some(())
    })
    .await;
    role.reports(
        "StopFailure",
        json!({"prompt_id":key, "error":"rate_limit"}),
    )
    .await;
    wait("the verified worker's undated stop", || {
        let state = adapter(core, &role.terminal)?;
        (state["binding"]["state"] == "at_limit"
            && state["binding"]["limit"]["resets_at"].is_null())
        .then_some(())
    })
    .await;
    role
}

fn stops_for_account(core: &Core, account: &Account) -> Vec<i64> {
    let shared = core.service().store_handle().unwrap();
    let store = shared.lock().unwrap();
    store
        .undated_limit_waits()
        .unwrap()
        .into_iter()
        .filter_map(|wait| (wait.account == account.id).then_some(wait.since))
        .collect()
}

async fn look(core: &Core, at: i64) {
    let service = core.service();
    service.pty.test_look_at_undated_limits(&service, at);
    let looked = now();
    wait("the fixture reader's minimum interval", || {
        (now() > looked + 1).then_some(())
    })
    .await;
}

struct UndatedPair {
    core: Core,
    vendor: Arc<Vendor>,
    owner: Client,
    pair: Pair,
    roles: [Role; 2],
    since: i64,
    last: i64,
}

async fn undated_pair() -> UndatedPair {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let (core, vendor, mut owner, pair) = with_pair(core).await;
    vendor.says(100, now() + 60 * MINUTE);
    vendor.without_window_end.store(true, Ordering::SeqCst);
    let roles = [
        limited_worker(&core, &mut owner, &pair, "first").await,
        limited_worker(&core, &mut owner, &pair, "second").await,
    ];
    let stops = stops_for_account(&core, &pair.first);
    assert_eq!(
        stops.len(),
        2,
        "both verified stops are in the account wait"
    );
    assert!(stops[1] < stops[0] + MINUTE);
    UndatedPair {
        core,
        vendor,
        owner,
        pair,
        roles,
        since: stops[0],
        last: stops[1],
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undated_claude_asks_on_due_slots_once_across_a_restart() {
    // Claude quota requests are disabled on Windows. There the clock must leave the stops
    // pending with no launches or questions.
    let read = usize::from(has_a_probe());
    for restart in [false, true] {
        let UndatedPair {
            mut core,
            vendor,
            mut owner,
            pair,
            roles,
            since,
            last,
        } = undated_pair().await;
        let count = || vendor.asked_of(&pair.first);
        let before = count();
        look(&core, since - 1).await;
        assert_eq!(count(), before);
        look(&core, last).await;
        assert_eq!(count(), before + read, "one early question for both stops");
        if has_a_probe() {
            let reading = stored(&core, &pair.first);
            assert_eq!(reading["verdict"], "full");
            assert!(reading["windows"][0]["resets_at"].is_null());
        }
        look(&core, last).await;
        look(&core, since + MINUTE - 1).await;
        assert_eq!(count(), before + read, "the first slot was already used");
        look(&core, since + MINUTE).await;
        assert_eq!(count(), before + 2 * read, "the one-minute slot");

        let expected = if restart {
            for role in &roles {
                allow(&mut owner, role, "ade", &["reset"], 0).await;
            }
            drop(roles);
            drop(owner);
            core.restart();
            let _owner = core.owner().await;
            assert_eq!(stops_for_account(&core, &pair.first), [since, last]);
            3
        } else {
            look(&core, since + 5 * MINUTE - 1).await;
            assert_eq!(count(), before + 2 * read);
            look(&core, since + 5 * MINUTE).await;
            assert_eq!(count(), before + 3 * read, "the five-minute slot");
            4
        };
        look(&core, since + 15 * MINUTE).await;
        assert_eq!(
            count(),
            before + expected * read,
            "the fifteen-minute look coalesces a missed five-minute slot after restart"
        );
        look(&core, since + 15 * MINUTE).await;
        assert_eq!(count(), before + expected * read);
        assert_eq!(stops_for_account(&core, &pair.first), [since, last]);
        assert_no_launch(&core);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undated_cut_refusal_keeps_the_account_reading_every_thirty_minutes() {
    // The plan for this account disallows a move. Both waits keep their original stop.
    let UndatedPair {
        core,
        vendor,
        owner: _owner,
        pair,
        roles: _roles,
        since,
        last,
    } = undated_pair().await;
    let read = usize::from(has_a_probe());
    let count = || vendor.asked_of(&pair.first);
    look(&core, last).await;
    let before = count();
    look(&core, since + HALF_HOUR).await;
    assert_eq!(count(), before + read, "one account question at handoff");
    assert_eq!(stops_for_account(&core, &pair.first), [since, last]);
    look(&core, since + HALF_HOUR).await;
    look(&core, since + 2 * HALF_HOUR - 1).await;
    assert_eq!(count(), before + read);
    look(&core, since + 2 * HALF_HOUR).await;
    assert_eq!(
        count(),
        before + 2 * read,
        "one account question at the next due slot"
    );
    assert_no_launch(&core);

    five_hour(
        &core,
        &pair.first,
        (20, now() + 60 * MINUTE),
        now().max(last + 1),
    );
    look(&core, since + 3 * HALF_HOUR).await;
    assert!(stops_for_account(&core, &pair.first).is_empty());
    assert_eq!(
        count(),
        before + 2 * read,
        "no quota question after the last hold clears"
    );
    assert_no_launch(&core);
}
