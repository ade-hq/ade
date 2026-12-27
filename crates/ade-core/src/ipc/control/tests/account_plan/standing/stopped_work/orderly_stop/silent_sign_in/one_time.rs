//! A look at the waits has one time: what it decides and what it writes on the work go by the same one
//! (docs/contracts/accounts.md 5.3).
use super::*;
use crate::pty::lifecycle::managed_plan::looks_at;

/// Event: the time of the next question passes while the core looks at the waits. That look finds
/// nothing to do yet, so the work goes on saying that the agent goes on, and from when.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_time_that_passes_within_a_look_takes_no_word_from_the_work() {
    let (team, role, work) = waits_for_the_client().await;
    let terminal = role.terminal["id"].as_str().unwrap();
    let service = team.core.service();
    let shared = service.store_handle().unwrap();
    // The looks of the core itself stand still while the case has the store.
    let mut store = wait("a wait with no try under way", || {
        let store = shared.lock().unwrap();
        (!service.pty.gate_moves(terminal)).then_some(store)
    })
    .await;
    let mut waits = skipped(&team.core, &role.terminal);
    assert_eq!(waits.len(), 1, "{waits:?}");
    let until = now() - 1;
    waits[0]["unanswered"]["since"] = json!(timestamp(until - 1_000));
    waits[0]["until"] = json!(timestamp(until));
    let changed = "UPDATE account_move_blocks SET skipped = ?2
                   WHERE terminal_id = ?1 AND cleared_at IS NULL";
    let values = params![terminal, json!(waits).to_string()];
    assert_eq!(team.core.db().execute(changed, values).unwrap(), 1);

    let nothing_due = looks_at(&service, &mut store, until - 1);
    let on_the_work = work.ended(&team.core);
    drop(store);
    assert!(nothing_due, "the look was to come before the end");
    println!("on the work after the look: {on_the_work}");
    assert_eq!(
        on_the_work["goes_on"], true,
        "the word is lost: {on_the_work}"
    );
    assert_eq!(on_the_work["until"], timestamp(until), "{on_the_work}");
}
