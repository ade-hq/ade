//! The two settings of the memory kept free at the start (local-engines.md 11.4) through core:
//! read, saved and reset, and read by the next launch.
use super::*;
use crate::settings::{
    GPU_KEPT_FREE_WITH_SCREEN, GPU_KEPT_FREE_WITHOUT_SCREEN, PREFERENCES_FILE, gpu_kept_free,
};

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

/// Writes the preferences file of the core's state folder as another program could leave it.
fn leave_preferences(core: &Core, body: &str) {
    let state = core.service().platform.paths.dirs().state.clone();
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join(PREFERENCES_FILE), body).unwrap();
}

/// Event: a saved 65 read as 65 while launches kept 4 GiB free (local-engines.md 11.4).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_value_that_a_launch_cannot_take_reads_as_the_default_the_launch_takes() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = owner(&core).await;
    leave_preferences(
        &core,
        &json!({GPU_KEPT_FREE_WITH_SCREEN: 65, GPU_KEPT_FREE_WITHOUT_SCREEN: 2.5}).to_string(),
    );

    assert_eq!(
        read(&mut owner, GPU_KEPT_FREE_WITH_SCREEN).await,
        (json!(4), false)
    );
    assert_eq!(
        read(&mut owner, GPU_KEPT_FREE_WITHOUT_SCREEN).await,
        (json!(1), false)
    );
    assert_eq!(next_launch(&core), (4 * GIB, GIB));
}

/// Event: the section stayed empty when the preferences file could not be read
/// (local-engines.md 11.4).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_preferences_file_answers_unavailable_and_keeps_the_file_and_the_defaults() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = owner(&core).await;
    leave_preferences(&core, "{ not json");

    for id in [GPU_KEPT_FREE_WITH_SCREEN, GPU_KEPT_FREE_WITHOUT_SCREEN] {
        for (op, args) in [
            ("settings.get", json!({"id": id})),
            ("settings.set", json!({"id": id, "value": 8})),
            ("settings.reset", json!({"id": id})),
        ] {
            let refused = owner.req(op, args).await;
            assert_eq!(refused["error"]["code"], "unavailable", "{op} {refused}");
            assert_eq!(
                refused["error"]["details"]["dependency"], "preferences",
                "{op} {refused}"
            );
        }
    }
    let state = core.service().platform.paths.dirs().state.clone();
    assert_eq!(
        std::fs::read_to_string(state.join(PREFERENCES_FILE)).unwrap(),
        "{ not json"
    );
    assert_eq!(next_launch(&core), (4 * GIB, GIB));
}

/// The schema of a failed protocol-1 response (core-ipc 2.10), compiled from every wire schema of
/// `contracts/core-ipc` so its references resolve.
fn error_response_v1() -> (boon::Schemas, boon::SchemaIndex) {
    let contracts =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contracts/core-ipc");
    let mut sources = Vec::new();
    for directory in [contracts.clone(), contracts.join("planned")] {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.to_string_lossy().ends_with(".schema.json") {
                sources.push(std::fs::read_to_string(path).unwrap());
            }
        }
    }
    let sources: Vec<&str> = sources.iter().map(String::as_str).collect();
    let mut compiler = crate::wire::decoder::compiler(&sources).unwrap();
    let mut schemas = boon::Schemas::new();
    let index = compiler
        .compile(
            "https://ade.invalid/core-ipc/v1/envelope.schema.json#/$defs/error_response_v1",
            &mut schemas,
        )
        .unwrap();
    (schemas, index)
}

/// Event: the strict schema of protocol 1 refused this answer, since `preferences` was missing
/// from the dependencies of `unavailable` (core-ipc 2.9, local-engines.md 11.4).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_answer_to_an_unreadable_preferences_file_passes_the_envelope_schema() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = owner(&core).await;
    leave_preferences(&core, "{ not json");
    let (schemas, error_response) = error_response_v1();

    for id in [GPU_KEPT_FREE_WITH_SCREEN, GPU_KEPT_FREE_WITHOUT_SCREEN] {
        for (op, args) in [
            ("settings.get", json!({"id": id})),
            ("settings.set", json!({"id": id, "value": 8})),
            ("settings.reset", json!({"id": id})),
        ] {
            let refused = owner.req(op, args).await;
            assert_eq!(
                refused["error"]["details"]["dependency"], "preferences",
                "{op} {refused}"
            );
            if let Err(error) = schemas.validate(&refused, error_response) {
                panic!("{op} breaks error_response_v1: {error:#}\n{refused}");
            }
        }
    }
}
