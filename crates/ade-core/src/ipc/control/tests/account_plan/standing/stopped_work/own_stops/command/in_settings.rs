//! The same where the settings name another payer than the plan (docs/contracts/accounts.md 1.7).
use super::*;
use payer_files::{Names, assert_value_stays_in};

/// Event: a worker waits for its checks in the background, its account reaches the ceiling, and the
/// settings send the next turn to somebody else's bill.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ceiling_waits_for_no_command_where_the_settings_name_another_payer() {
    for names in Names::KINDS {
        let core = looks_often("");
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let worker = beside_a_command(&core, &mut owner, &pair).await;
        hear_notices(&core);
        let file = names.written(&core, &pair.first);
        println!("{names:?}");
        ceiling(&core, &pair.first, 50);
        pair.first.reading(&core, 60, now() + 60 * MINUTE);
        check_gates(&core, &pair.project);
        // Either the stop comes or the wait for the command, and only the stop may.
        let until = || core.service().pty.test_command_wait(id(&worker.terminal));
        wait("the stop or the wait", || {
            let runs = terminal_generation(&core, &worker.terminal, 1).is_some();
            (!runs || until().is_some()).then_some(())
        })
        .await;
        assert_eq!(until(), None, "it waits for the command on {names:?}");
        stopped(&core, &worker.terminal).await;
        let told = stop_notice(&core).await;
        assert!(told.contains(CUT_AT_COST[0]), "{told}");
        assert_value_stays_in(&file, &core, &[&json!(told)]);
    }
}

/// With the token of the person's own subscription alone the ceiling waits as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ceiling_waits_for_a_command_where_the_settings_hold_the_persons_own_token() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = beside_a_command(&core, &mut owner, &pair).await;
    Names::Token.written(&core, &pair.first);
    ceiling(&core, &pair.first, 50);
    pair.first.reading(&core, 60, now() + 60 * MINUTE);
    check_gates(&core, &pair.project);
    waits_until(&core, &worker.terminal).await;
}

/// Event: the first account has room again, and the agent waits for a command on the second one,
/// whose settings name another payer by now. The return waits for nothing there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_return_waits_for_no_command_where_the_settings_name_another_payer() {
    for names in [Names::Key, Names::Address, Names::Unreadable] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let reset = far_reset();
        approve_claude_copy(&core, &pair.project, &[&pair.second]);
        let (first, second, mut peer) = move_at_gate(&core, &mut owner, &pair, reset).await;
        approve_claude_copy(&core, &pair.project, &[&pair.first]);
        let current = json!({"id": first["terminal"]["id"], "generation": 2});
        for (event, mut payload) in [
            ("UserPromptSubmit", json!({"prompt": "Push and wait"})),
            ("Stop", leaves_a_command()),
        ] {
            payload["hook_event_name"] = json!(event);
            payload["session_id"] = json!(second.session);
            hook(&mut peer, &current, event, payload).await;
        }
        names.written(&core, &pair.second);
        let reset = reset_comes(&core, reset);
        wait("the recorded window reset", || {
            (now() > reset).then_some(())
        })
        .await;
        under_lock(&core, || pair.first.reading(&core, 20, reset + FIVE_HOURS));
        report_idle(&mut peer, &current, &second).await;
        println!("{names:?}");
        check_gates(&core, &pair.project);
        let returned = core.launches.recv_timeout(BOUND);
        let returned = returned.expect("the return waits for the command");
        assert_resume(&returned, &pair.first, &second);
    }
}
