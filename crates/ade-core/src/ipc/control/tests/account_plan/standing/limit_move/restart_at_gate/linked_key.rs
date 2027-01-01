//! Startup after a stop at the gate when the plan's only spare is a linked key (ADE-924).
use super::*;

/// A worker with a task, stopped at its used-up limit before any move row was written.
async fn stopped_at_the_used_up_limit() -> (Scene, Work) {
    let mut scene = Scene::new().await;
    let (work, _) = give_work(&mut scene).await;
    scene.cut_before_move_row(100).await;
    assert_ne!(work.ended(&scene.core)["reason"], "no_account");
    (scene, work)
}

fn no_account_notices(told: &[(Value, String)]) -> usize {
    told.iter()
        .filter(|(notice, _)| notice["result"] == "no_account")
        .count()
}

// Road 5 of the linked key: the startup choice weighs the spare as any other target, so a key
// with no spending limit takes nobody, and the one who gave the work hears that it stopped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gate_restart_does_not_move_onto_a_linked_key() {
    let (mut scene, work) = stopped_at_the_used_up_limit().await;
    key_without_limit::mark_key_without_limit(&scene.core, &scene.pair.second);

    scene.restart().await;
    wait(
        "the ordinary no-account result from the startup choice",
        || (work.ended(&scene.core)["reason"] == "no_account").then_some(()),
    )
    .await;
    assert_waiting_at_the_gate(&mut scene, "vendor_limit").await;
    assert!(
        scene.moves().is_empty(),
        "a move onto the linked key was admitted: {:?}",
        scene.moves()
    );
    let told = work.told(&scene.core);
    println!("ADE924 gate restart, the spare is a linked key: {told:?}");
    assert_eq!(
        no_account_notices(&told),
        1,
        "the one who gave the work is told once that no account took it: {told:?}"
    );
    linked_key_roads::assert_no_key_handed_out(&scene.core);

    scene.restart().await;
    scene.stays(&[1]).await;
    assert_eq!(work.told(&scene.core), told);
    assert!(scene.moves().is_empty());
    linked_key_roads::assert_no_key_handed_out(&scene.core);
}

// The control: the same stop with the spare still a subscription moves the worker there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_gate_restart_moves_onto_the_same_spare_while_it_is_a_subscription() {
    let (mut scene, work) = stopped_at_the_used_up_limit().await;

    scene.restart().await;
    let _successor = scene.resume_on(&scene.pair.second).await;
    scene.stays(&[1, 2]).await;
    assert_eq!(scene.moves().len(), 1);
    assert_ne!(work.ended(&scene.core)["reason"], "no_account");
    let told = work.told(&scene.core);
    assert_eq!(
        no_account_notices(&told),
        0,
        "the agent moved, so nobody is told that no account took it: {told:?}"
    );
    linked_key_roads::assert_no_key_handed_out(&scene.core);
}
