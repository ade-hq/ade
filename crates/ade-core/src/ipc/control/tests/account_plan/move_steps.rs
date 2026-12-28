//! What a move writes on its way, and what the page hears of it (accounts.md 5.4).
use super::*;

const HOUR: i64 = 3_600_000;

/// The states of the agent's move in the order that a window hears them, up to its end.
async fn states(events: &mut Client, terminal: &Value) -> Vec<String> {
    let mut heard = Vec::new();
    loop {
        let event = events.read().await;
        let moved = &event["data"]["move"];
        if event["name"] != "account.move.updated" || moved["terminal_id"] != terminal["id"] {
            continue;
        }
        let state = moved["state"].as_str().unwrap().to_owned();
        let ended = ["done", "failed"].contains(&state.as_str());
        heard.push(state);
        if ended {
            return heard;
        }
    }
}

/// Event: an account is used up. The gate has stopped the agent before the move begins, or a
/// person restarts one that still runs. Each state is written and told once, since each write
/// holds up everybody else who waits for the store.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_writes_each_state_once_and_stops_only_an_agent_that_runs() {
    for runs in [false, true] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        // The case checks the gates itself.
        core.service().pty.test_queue_turn_gates();
        if runs {
            let accounts = [(&pair.first, None), (&pair.second, None)];
            plan(&core, &pair.project, &accounts, &[], false);
        }
        let (started, source) = core
            .launch(
                &mut owner,
                &pair.project,
                &pair.first.id,
                "worker",
                "worker",
            )
            .await;
        let terminal = &started["terminal"];
        let mut peer = verified_claude(&core, terminal, &source, false).await;
        if runs {
            // The person asks for the plan, not a specific account. Auto-moves are off.
            let organization = Uuid::now_v7();
            claude_copy_organizations(&source, &pair.second, organization, organization);
        } else {
            approve_claude_copy(&core, &pair.project, &[&pair.second]);
        }
        idle(&core, &mut peer, terminal, &source).await;
        let (mut events, _) = core.hello(core.owner_pid, None, FEATURES).await;
        ok(&events
            .req("events.subscribe", json!({"topics":["accounts"]}))
            .await);

        pair.first.reading(&core, 100, now() + HOUR);
        let pressed = runs.then(|| {
            let args = json!({"role_id":started["role"]["id"], "expect_generation":1,
                "grace_ms":0, "session":"resume", "by_plan":true});
            tokio::spawn(
                async move { owner.mutation("agent.relaunch", args, Uuid::now_v7()).await },
            )
        });
        if !runs {
            check_gates(&core, &pair.project);
        }
        let next = last_launch(&core);
        assert_resume(&next, &pair.second, &source);
        let carried: Option<String> = core
            .db()
            .query_row("SELECT carried FROM account_moves", [], |row| row.get(0))
            .unwrap();
        let carried = carried.expect("the copied file on record before the next process runs");
        assert!(carried.contains(&source.session), "{carried}");

        let current = json!({"id":terminal["id"], "generation":2});
        let _proof = verified_claude(&core, &current, &next, true).await;
        let mut expected = vec!["preparing", "starting", "verifying", "done"];
        if runs {
            expected.insert(0, "stopping");
        }
        assert_eq!(
            states(&mut events, terminal).await,
            expected,
            "the states of a move, the agent runs: {runs}"
        );
        if let Some(pressed) = pressed {
            assert_account(ok(&pressed.await.unwrap()), &pair.second);
        }
        assert_no_launch(&core);
    }
}
