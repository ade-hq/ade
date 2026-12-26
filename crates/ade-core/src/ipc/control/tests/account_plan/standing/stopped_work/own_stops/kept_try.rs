//! The one try that is kept for the account that a move left is behind the reset of that account,
//! whatever asks the recovery to look before it (docs/contracts/recovery.md, "Automatic recovery").
use super::*;

/// Every pass of the recovery that the last change can wake is over, and no try runs.
async fn looked(core: &Core) {
    let service = core.service();
    let running = "recovery_episodes WHERE state IN ('starting', 'verifying', 'watching')";
    for _ in 0..2 {
        // The first of the two passes began after this moment, and it is over.
        let begun = service.recovery.passes_begun();
        wait("a whole pass of the recovery with no try left", || {
            let passed = service.recovery.passes_begun() >= begun + 2;
            (passed && counted_rows(core, running) == 0).then_some(())
        })
        .await;
    }
}

/// Event: the three tries are spent, and before the reset of the left account the recovery looks
/// again and again: the account where the agent stands is read three times, the left one is read
/// once and is as full as it was, and a look is asked for, as an edit of the plan asks for one.
/// Nothing starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_starts_before_the_reset_of_the_account_that_was_left() {
    let (core, pair, _worker, reset, starts) = tries_spent_on_the_second_account().await;
    let before = starts.lock().unwrap().len();
    let current = || pair.second.reading(&core, 10, reset);
    let left = || pair.first.reading(&core, 100, reset);
    let asked = || looks_again(&core);
    let wakes: [&dyn Fn(); 5] = [&current, &current, &current, &left, &asked];
    let mut began = Vec::new();
    for wake in wakes {
        under_lock(&core, wake);
        looked(&core).await;
        began.push(starts.lock().unwrap().len() - before);
        eprintln!("ran: starts since the tries were spent {began:?}");
    }
    assert!(now() < reset, "looked before the reset");
    assert_eq!(began, [0; 5], "{}", whole_record(&core));
    assert_eq!(waiting(&core), (2, Some("limit".into()), Some(reset)));
}

/// Event: before its announced reset the left account is read and shows room. The kept try is made
/// at once, on that account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn room_on_the_left_account_before_its_reset_brings_the_kept_try_there() {
    let (core, pair, _worker, reset, starts) = tries_spent_on_the_second_account().await;
    let before = starts.lock().unwrap().len();
    under_lock(&core, || pair.first.reading(&core, 10, reset));
    wait("the kept try", || {
        (starts.lock().unwrap().len() > before).then_some(())
    })
    .await;
    assert!(now() < reset, "made before the reset");
    let made = starts.lock().unwrap()[before].clone();
    assert_eq!(
        made,
        Some(pair.first.home.clone()),
        "{}",
        whole_record(&core)
    );
}
