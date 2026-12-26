//! An agent goes back to the account that it left at a limit once that one has reset
//! (docs/contracts/pick.md, "Failback").
use super::*;

/// Several looks at the tab and at the gates.
const LONG_ENOUGH: Duration = Duration::from_millis(1_500);

/// Another agent on the first account shows the window that began with the reset. The status line
/// says nothing about the sign-in, so a return has to ask the client.
fn has_room_again(core: &Core, pair: &Pair, reset: i64) {
    core.service().accounts.proofs.age(2 * MINUTE);
    under_lock(core, || {
        pair.first.reading(core, 20, reset + FIVE_HOURS);
        core.db()
            .execute(
                "UPDATE account_readings
                 SET reading = json_set(reading, '$.source', 'claude_statusline')
                 WHERE account_id = ?1",
                [&pair.first.id],
            )
            .unwrap();
    });
}

/// The agent runs well where it is. A new session on the first account would leave its conversation
/// behind for one answer that did not come.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_return_waits_for_a_silent_client_and_keeps_the_conversation() {
    println!(
        "ADE-473 entered fixture: a_return_waits_for_a_silent_client_and_keeps_the_conversation"
    );
    let mut core = usage_looks_often("");
    let vendor = with_readings(&mut core);
    // A new session could begin there: its pack has a place, as in a real project.
    let packs = pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let reset = now() / 1_000 * 1_000 + 6_000;
    let (first, second, mut peer) = move_at_gate(&core, &mut owner, &pair, reset).await;
    let terminal = json!({"id": first["terminal"]["id"], "generation": 2});
    wait("the recorded window reset", || {
        (now() > reset).then_some(())
    })
    .await;
    has_room_again(&core, &pair, reset);
    let asked = vendor.asked_of(&pair.first);
    report_idle(&mut peer, &terminal, &second).await;
    wait("the question to the first account", || {
        check_gates(&core, &pair.project);
        (vendor.asked_of(&pair.first) > asked).then_some(())
    })
    .await;
    for _ in 0..5 {
        check_gates(&core, &pair.project);
        tokio::time::sleep(LONG_ENOUGH / 5).await;
    }
    assert_eq!(packs.load(Ordering::Acquire), 0, "no handover was begun");
    assert_no_launch(&core);
    assert!(terminal_generation(&core, &terminal, 2).is_some());
    assert_eq!(vendor.asked_of(&pair.first), asked + 1, "it is asked later");
    assert!(pending_failback(&core, &first), "the return is still due");

    vendor.says(20, reset + FIVE_HOURS);
    assert_resume(&last_launch(&core), &pair.first, &second);
    println!(
        "ADE-473 finished assertions: a_return_waits_for_a_silent_client_and_keeps_the_conversation"
    );
}
