//! A look for extra charges that the stop of adehq cut off (docs/contracts/recovery.md).
use super::*;

/// Event: adehq is closed while a recovery asks the client about extra charges, for the first time
/// and for the second. The client leaves once the stopping core can save nothing more.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_look_that_the_stop_of_adehq_cut_off_is_no_silence() {
    if !require_probe() {
        return;
    }
    for second in [false, true] {
        let (mut core, vendor, mut owner, pair) = claude_wait_scene().await;
        let account = &pair.first;
        let (started, _peer) = start_claude_for_reboot(&core, &mut owner, &pair, "first").await;
        know_charges(&mut owner, account, "unknown").await;
        if second {
            restart_and_look(&mut core).await;
            waiting_role(&core, &started);
            move_due_look_into_the_past(&core, account, MINUTE);
        } else {
            // The first look is the one that is cut off.
            core.restart();
            let _owner = core.owner().await;
        }
        let before = vendor.asked_of(account);

        vendor.silent.store(true, Ordering::SeqCst);
        let service = core.service();
        let cut = thread::spawn(move || crate::supervisor::duty::tick(&service));
        wait("the question about extra charges", || {
            (vendor.asked_of(account) > before).then_some(())
        })
        .await;
        let closed = |trace: &[TraceEvent]| {
            let is_it = |event: &&TraceEvent| {
                matches!(
                    event.stage,
                    Stage::Core("store.closed" | "store.close_unconfirmed")
                )
            };
            trace.iter().filter(is_it).count()
        };
        let (trace, client) = (core.trace.clone(), vendor.clone());
        let stops = closed(&trace.0.lock().unwrap());
        let leaves = thread::spawn(move || {
            let until = Instant::now() + BOUND;
            while closed(&trace.0.lock().unwrap()) == stops && Instant::now() < until {
                thread::sleep(Duration::from_millis(5));
            }
            client.silent.store(false, Ordering::SeqCst);
        });
        core.restart();
        leaves.join().unwrap();
        // As in a process of its own, nothing of the closed core runs beside the next look.
        cut.join().unwrap();
        let _owner = core.owner().await;
        look(&core);
        assert_eq!(
            vendor.asked_of(account),
            before + 2,
            "the look that was cut off counted as silence, a second one {second}"
        );
        let next = next_look(&core, account);
        let step = if second { 5 * MINUTE } else { MINUTE };
        assert_eq!(next.1 - next.0, step, "a second one {second}");
        assert_eq!(waiting_role(&core, &started).attempts, 0);
        assert!(terminal_generation(&core, &started["terminal"], 2).is_none());
    }
}
