//! The two settings of the memory kept free at the start (local-engines.md 11.4) through core:
//! read, saved and reset, and read by the next launch.
use super::*;
use crate::settings::{GPU_KEPT_FREE_WITH_SCREEN, GPU_KEPT_FREE_WITHOUT_SCREEN, gpu_kept_free};

const GIB: u64 = 1024 * 1024 * 1024;

async fn owner(core: &Core) -> Client {
    core.owner().await;
    core.hello(core.owner_pid, None, FEATURES).await.0
}

async fn read(owner: &mut Client, id: &str) -> (Value, bool) {
    let response = owner.req("settings.get", json!({"id": id})).await;
    let result = ok(&response);
    (
        result["value"].clone(),
        result["configured"].as_bool().unwrap(),
    )
}

/// What the next vLLM launch keeps free, read as a launch reads it.
fn next_launch(core: &Core) -> (u64, u64) {
    let kept = gpu_kept_free(core.service().platform.paths.as_ref());
    (kept.with_screen, kept.without_screen)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owner_reads_saves_and_resets_both_values_and_the_next_launch_takes_them() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = owner(&core).await;
    assert_eq!(
        read(&mut owner, GPU_KEPT_FREE_WITH_SCREEN).await,
        (json!(4), false)
    );
    assert_eq!(
        read(&mut owner, GPU_KEPT_FREE_WITHOUT_SCREEN).await,
        (json!(1), false)
    );
    assert_eq!(next_launch(&core), (4 * GIB, GIB));

    for (id, value) in [
        (GPU_KEPT_FREE_WITH_SCREEN, 0),
        (GPU_KEPT_FREE_WITHOUT_SCREEN, 12),
    ] {
        let saved = owner
            .req("settings.set", json!({"id": id, "value": value}))
            .await;
        assert_eq!(ok(&saved)["value"], value, "{id}");
        assert_eq!(read(&mut owner, id).await, (json!(value), true), "{id}");
    }
    assert_eq!(next_launch(&core), (0, 12 * GIB));

    let reset = owner
        .req("settings.reset", json!({"id": GPU_KEPT_FREE_WITH_SCREEN}))
        .await;
    assert_eq!(ok(&reset)["value"], 4);
    assert_eq!(read(&mut owner, GPU_KEPT_FREE_WITH_SCREEN).await.0, 4);
    assert_eq!(next_launch(&core), (4 * GIB, 12 * GIB));
    let reset = owner
        .req(
            "settings.reset",
            json!({"id": GPU_KEPT_FREE_WITHOUT_SCREEN}),
        )
        .await;
    assert_eq!(ok(&reset)["value"], 1);
    assert_eq!(next_launch(&core), (4 * GIB, GIB));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_value_outside_0_to_64_is_refused_and_the_next_launch_keeps_the_saved_one() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = owner(&core).await;
    let saved = owner
        .req(
            "settings.set",
            json!({"id": GPU_KEPT_FREE_WITH_SCREEN, "value": 6}),
        )
        .await;
    assert_eq!(ok(&saved)["value"], 6);
    for value in [json!(-1), json!(65), json!(2.5), json!("4"), Value::Null] {
        let refused = owner
            .req(
                "settings.set",
                json!({"id": GPU_KEPT_FREE_WITH_SCREEN, "value": value}),
            )
            .await;
        assert_eq!(refused["error"]["code"], "invalid_argument", "{refused}");
        assert!(
            refused["error"]["details"]["expected"].is_string(),
            "{refused}"
        );
    }
    assert_eq!(next_launch(&core), (6 * GIB, GIB));
}
