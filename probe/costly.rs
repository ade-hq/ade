
// Probe only: no start on an account that costs beyond a plan (ADE-835, the money rule).

#[derive(Clone, Copy, PartialEq, Debug)]
enum Costly {
    /// The agent's own account costs, and its announced time passes or it is read with room.
    Own,
    /// The plan's other account costs, the same way.
    Other,
    /// The other account costs and has never been read; a person presses start.
    Press,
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
        if scene != Costly::Press {
            recovers_after_a_reset(&mut owner, &role).await;
        }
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
                Costly::Press => {
                    pair.second.reading(&core, 100, later);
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
        if scene == Costly::Press {
            under_lock(&core, || {
                let sql = "DELETE FROM account_readings WHERE account_id = ?1";
                core.db().execute(sql, [&pair.second.id]).unwrap();
            });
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
        } else if scene != Costly::Press {
            past_reset(&core, reset, || {}).await;
        }
        if scene == Costly::Press {
            let relaunch = json!({"role_id": role, "expect_generation": 1, "session": "resume"});
            let answer = owner
                .mutation("agent.relaunch", relaunch, Uuid::now_v7())
                .await;
            eprintln!("{case}: the press is answered {}", answer["error"]);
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
async fn costly_other_after_its_time() {
    costly_scene(Costly::Other, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn costly_press_of_a_person() {
    costly_scene(Costly::Press, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn costly_own_with_a_fresh_reading() {
    costly_scene(Costly::Own, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn costly_other_with_a_fresh_reading() {
    costly_scene(Costly::Other, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn costly_press_with_a_fresh_reading() {
    costly_scene(Costly::Press, true).await;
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
        works_again(&core);
        let mut owner = core.owner().await;
        if let Some(change) = &change {
            let mut args = change.clone();
            args["account_id"] = json!(pair.first.id);
            ok(&owner.req("account.update", args).await);
        }
        if fresh {
            past_reset(&core, reset, || {
                pair.first.reading(&core, 20, now() + 300 * MINUTE);
            })
            .await;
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
            Some(home) if home.as_deref() == Some(pair.first.home.as_os_str()) => {
                "the account in question"
            }
            Some(home) if home.as_deref() == Some(pair.second.home.as_os_str()) => {
                "the second account, where the agent stands"
            }
            Some(_) => "another account",
        };
        let _ = &worker;
        let rows = owner.req("account.list", json!({})).await;
        for one in rows["result"]["accounts"].as_array().into_iter().flatten() {
            eprintln!("{case}: {} is {} overage {}", one["label"], one["kind"], one["overage"]);
        }
        eprintln!("{case}: started on {on}");
        if change.is_some() && on == "the account in question" {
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
