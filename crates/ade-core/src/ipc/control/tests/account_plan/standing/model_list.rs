//! A role starts while Claude Code is still to be asked for its models (ADE-841).
use std::time::Instant;

use ade_platform::{HostOs, host_os};

use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_starts_while_the_list_of_models_is_awaited() {
    let core = if host_os() == HostOs::Windows {
        Core::start_with_config(
            FakeContainment::Cgroup,
            "recovery_tick_ms = 50\nreading_min_interval_ms = 1\n",
        )
    } else {
        looks_often("reading_min_interval_ms = 1\n")
    };
    let (_core, vendor, mut owner, pair) = with_pair(core).await;
    vendor.says(10, now() + 3_600_000);
    vendor.stays.store(true, Ordering::SeqCst);
    // Adding the account brought no list, and another version of the client is asked anew: this
    // reading leaves it to be asked.
    vendor.updated.store(true, Ordering::SeqCst);
    ok(&owner
        .req("account.read_limits", json!({"account_id": pair.first.id}))
        .await);
    assert_eq!(
        (vendor.asked(), vendor.listed.load(Ordering::SeqCst)),
        (1, 0)
    );
    let asked = Instant::now();
    let started = start(&mut owner, &pair.project, "dev").await;
    let took = asked.elapsed();
    assert_account(ok(&started), &pair.first);
    assert!(took < Duration::from_secs(2), "{took:?}");
    assert_eq!(vendor.listed.load(Ordering::SeqCst), 0);
    wait("the list to be asked", || {
        (vendor.listed.load(Ordering::SeqCst) == 1).then_some(())
    })
    .await;
    println!("ADE-473 finished assertions: an_agent_starts_while_the_list_of_models_is_awaited");
}
