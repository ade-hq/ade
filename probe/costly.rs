
// Probe only: no start on an account that costs beyond a plan (ADE-835, the money rule).

#[derive(Clone, Copy, PartialEq, Debug)]
enum Costly {
    /// The agent's own account costs, and its announced time passes or it is read with room.
    Own,
    /// The plan's other account costs, the same way.
    Other,
}

async fn costly_scene(scene: Costly, fresh: bool) {
    let changes = [
        None,
        Some(json!({"kind": "api_key"})),
        Some(json!({"overage": "possible"})),
        Some(json!({"overage": "unknown"})),
    ];
    let mut bad = Vec::new();
    for change in changes {
        let case = format!("PROBE costly {scene:?} fresh={fresh} change={change:?}");
        let core = recovering();
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let worker = Worker::idle(&core, &mut owner, &pair).await;
        let role = worker.started["role"]["id"].clone();
        recovers_after_a_reset(&mut owner, &role).await;
        for account in [&pair.first, &pair.second] {
            fs::write(account.home.join("remote-settings.json"), "{}").unwrap();
        }
        let reset = far_reset();
        let later = now() + 300 * MINUTE;
        under_lock(&core, || {
            pair.first.reading(&core, 60, reset);
            match scene {
                Costly::Own => {
                    pair.second.reading(&core, 100, later);
                }
                Costly::Other => {
                    pair.second.reading(&core, 100, reset);
                }
            }
        });
        let share = [(&pair.first, Some(50)), (&pair.second, None)];
        plan(&core, &pair.project, &share, &[], true);
        check_gates(&core, &pair.project);
        stopped(&core, &worker.terminal).await;
        wait("the notice", || {
            (!worker.work.told(&core).is_empty()).then_some(())
        })
        .await;
        two_looks(&core).await;
        assert_no_launch(&core);

        let paid = match scene {
            Costly::Own => &pair.first,
            _ => &pair.second,
        };
        if let Some(change) = &change {
            let mut args = change.clone();
            args["account_id"] = json!(paid.id);
            ok(&owner.req("account.update", args).await);
        }
        if scene == Costly::Other {
            under_lock(&core, || {
                pair.first.reading(&core, 100, later);
            });
        }
        if fresh {
            under_lock(&core, || {
                paid.reading(&core, 20, later);
                looks_again(&core);
            });
        } else {
            past_reset(&core, reset, || {}).await;
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
        two_looks(&core).await;
        let started = core.launches.try_recv().ok().map(|launch| {
            launch
                .env
                .get(std::ffi::OsStr::new("CLAUDE_CONFIG_DIR"))
                .map(std::ffi::OsStr::to_owned)
        });
        let on = match &started {
            None => "nothing",
            Some(home) if home.as_deref() == Some(paid.home.as_os_str()) => "the account in question",
            Some(_) => "another account",
        };
        let episodes: Vec<String> = {
            let db = core.db();
            let sql = "SELECT state || ' ' || coalesce(reason, '-') || ' ' ||
                       coalesce(wait_reason, '-') FROM recovery_episodes ORDER BY rowid";
            let mut statement = db.prepare(sql).unwrap();
            statement
                .query_map([], |row| row.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        eprintln!("{case}: started on {on}; episodes {episodes:?}");
        if change.is_some() && on == "the account in question" {
            bad.push(case);
        }
    }
    assert!(bad.is_empty(), "started on an account that costs: {bad:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn costly_own_after_its_time() {
    costly_scene(Costly::Own, false).await;
}



#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn costly_own_with_a_fresh_reading() {
    costly_scene(Costly::Own, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn costly_other_with_a_fresh_reading() {
    costly_scene(Costly::Other, true).await;
}


/// The account that a move left costs: the kept try goes back to it by its announced time, or by a
/// fresh reading with room.
async fn costly_left(fresh: bool) {
    let changes = [
        None,
        Some(json!({"kind": "api_key"})),
        Some(json!({"overage": "possible"})),
        Some(json!({"overage": "unknown"})),
    ];
    let mut bad = Vec::new();
    for change in changes {
        let case = format!("PROBE costly Left fresh={fresh} change={change:?}");
        let (core, pair, worker, reset, _) = tries_spent_on_the_second_account().await;
        for account in [&pair.first, &pair.second] {
            fs::write(account.home.join("remote-settings.json"), "{}").unwrap();
        }
        let named = |core: &Core| {
            let mut on = Vec::new();
            while let Ok(launch) = core.launches.try_recv() {
                let home = launch
                    .env
                    .get(std::ffi::OsStr::new("CLAUDE_CONFIG_DIR"))
                    .map(std::ffi::OsStr::to_owned);
                on.push(match home.as_deref() {
                    Some(home) if home == pair.first.home.as_os_str() => "first",
                    Some(home) if home == pair.second.home.as_os_str() => "second",
                    _ => "other",
                });
            }
            on
        };
        let mut owner = core.owner().await;
        if let Some(change) = &change {
            let mut args = change.clone();
            args["account_id"] = json!(pair.first.id);
            ok(&owner.req("account.update", args).await);
        }
        eprintln!("{case}: launches of the set-up {:?}", named(&core));
        works_again(&core);
        tokio::time::sleep(Duration::from_secs(2)).await;
        eprintln!("{case}: launches before the time {:?}", named(&core));
        past_reset(&core, reset, || {
            if fresh {
                pair.first.reading(&core, 20, now() + 300 * MINUTE);
            }
        })
        .await;
        tokio::time::sleep(Duration::from_secs(3)).await;
        two_looks(&core).await;
        let after = named(&core);
        let _ = &worker;
        let episodes: Vec<String> = {
            let db = core.db();
            let sql = "SELECT state || ' ' || coalesce(reason, '-') || ' ' ||
                       coalesce(wait_reason, '-') FROM recovery_episodes ORDER BY rowid";
            let mut statement = db.prepare(sql).unwrap();
            statement
                .query_map([], |row| row.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        eprintln!("{case}: started on {after:?}; episodes {episodes:?}");
        if change.is_some() && after.contains(&"first") {
            bad.push(case);
        }
    }
    assert!(bad.is_empty(), "started on an account that costs: {bad:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn costly_left_after_its_time() {
    costly_left(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn costly_left_with_a_fresh_reading() {
    costly_left(true).await;
}

/// What a person's press is answered where one account costs. The cost is set before the agent
/// stops and the plan moves nobody, so nothing starts before the press.
async fn costly_press(own: bool, fresh: bool) {
    let changes = [
        None,
        Some(json!({"kind": "api_key"})),
        Some(json!({"overage": "possible"})),
        Some(json!({"overage": "unknown"})),
    ];
    let mut bad = Vec::new();
    for change in changes {
        for relaunch in [true, false] {
            let press = if relaunch { "relaunch" } else { "new start" };
            let case = format!("PROBE press own={own} fresh={fresh} {press} change={change:?}");
            let core = recovering();
            let mut owner = core.owner().await;
            let pair = Pair::claude(&core, &mut owner, false).await;
            let worker = Worker::idle(&core, &mut owner, &pair).await;
            let role = worker.started["role"]["id"].clone();
            for account in [&pair.first, &pair.second] {
                fs::write(account.home.join("remote-settings.json"), "{}").unwrap();
            }
            let paid = if own { &pair.first } else { &pair.second };
            under_lock(&core, || {
                pair.first.reading(&core, 60, far_reset());
            });
            // The core does not stop an agent on an account that costs, so the agent's own account
            // gets its cost after the stop. No move is made by itself, so nothing starts before the
            // press either way.
            if let (false, Some(change)) = (own, &change) {
                let mut args = change.clone();
                args["account_id"] = json!(paid.id);
                ok(&owner.req("account.update", args).await);
            }
            let share = [(&pair.first, Some(50)), (&pair.second, None)];
            plan(&core, &pair.project, &share, &[], false);
            check_gates(&core, &pair.project);
            stopped(&core, &worker.terminal).await;
            two_looks(&core).await;
            if let (true, Some(change)) = (own, &change) {
                let mut args = change.clone();
                args["account_id"] = json!(paid.id);
                ok(&owner.req("account.update", args).await);
                two_looks(&core).await;
            }
            let early = core.launches.try_recv().is_ok();
            eprintln!("{case}: a launch before the press: {early}");
            if fresh {
                under_lock(&core, || {
                    paid.reading(&core, 20, now() + 300 * MINUTE);
                });
            }
            let answer = if relaunch {
                let args = json!({"role_id": role, "expect_generation": 1, "session": "resume"});
                owner.mutation("agent.relaunch", args, Uuid::now_v7()).await
            } else {
                start(&mut owner, &pair.project, "another").await
            };
            let error = &answer["error"];
            let candidates: Vec<Value> = error["details"]["candidates"]
                .as_array()
                .map(|list| {
                    list.iter()
                        .map(|one| json!([one["account_id"], one["reasons"]]))
                        .collect()
                })
                .unwrap_or_default();
            eprintln!(
                "{case}: answer code {} reason {} candidates {candidates:?} (first {} second {})",
                error["code"], error["details"]["reason"], pair.first.id, pair.second.id
            );
            tokio::time::sleep(Duration::from_secs(2)).await;
            let started = core.launches.try_recv().ok().map(|launch| {
                launch
                    .env
                    .get(std::ffi::OsStr::new("CLAUDE_CONFIG_DIR"))
                    .map(std::ffi::OsStr::to_owned)
            });
            let on = match &started {
                None => "nothing",
                Some(home) if home.as_deref() == Some(paid.home.as_os_str()) => {
                    "the account in question"
                }
                Some(_) => "another account",
            };
            eprintln!("{case}: started on {on}");
            if change.is_some() && on == "the account in question" {
                bad.push(case);
            }
        }
    }
    assert!(bad.is_empty(), "started on an account that costs: {bad:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn costly_press_on_the_other_account() {
    costly_press(false, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn costly_press_on_the_other_account_with_a_fresh_reading() {
    costly_press(false, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn costly_press_on_the_own_account() {
    costly_press(true, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn costly_press_on_the_own_account_with_a_fresh_reading() {
    costly_press(true, true).await;
}
