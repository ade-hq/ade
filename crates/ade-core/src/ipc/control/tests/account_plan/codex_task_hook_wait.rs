use super::*;

const TASK_TITLE: &str = "Review the fixture transcript";
const TASK_PROMPT: &str = "Use the fixture transcript as evidence";

async fn task_assignments(owner: &mut Client, task: &Value) -> Value {
    let response = owner
        .req("task.get", json!({"task":{"task_id":task}}))
        .await;
    ok(&response)["task"]["assignments"].clone()
}

async fn holds_task_until_current_hooks_are_trusted(saved_hash: Option<(&str, bool)>) {
    let core = Core::start(FakeContainment::Cgroup);
    let launches = fake_codex_at_version(&core, "0.178.0", |_, _| {}, |_, _| {});
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-fixture").await;
    account.catalogue(&["gpt-6.2-sol"]);
    account.reading(&core, 20, now() + 3_600_000);

    if let Some((hash, enabled)) = saved_hash {
        let config = account.home.join("config.toml");
        let mut saved = fs::read_to_string(&config).unwrap();
        let source = if cfg!(windows) {
            r"C:\<session-flags>\config.toml"
        } else {
            "/<session-flags>/config.toml"
        };
        for event in ["session_start", "permission_request", "user_prompt_submit"] {
            let key = json!(format!("{source}:{event}:0:0"));
            saved.push_str(&format!(
                "\n[hooks.state.{key}]\ntrusted_hash = {hash:?}\nenabled = {enabled}\n"
            ));
        }
        fs::write(config, saved).unwrap();
    }

    let created = owner
        .mutation(
            "task.create",
            json!({"project_id":project,"kind":"routine","title":TASK_TITLE}),
            Uuid::now_v7(),
        )
        .await;
    let task = &ok(&created)["task"]["id"];
    let before = task_assignments(&mut owner, task).await;
    assert!(
        before.is_array(),
        "task.get must return the task assignments"
    );
    let answer = owner
        .mutation(
            "agent.start",
            json!({"project_id":project,"role":{"key":"worker","title":"Worker"},
                "client":"codex","account_id":account.id,"model":"gpt-6.2-sol",
                "cwd":{"kind":"project"},"control":{"set":"worker"},
                "task":{"task_id":task,"purpose":"work"},"prompt":TASK_PROMPT}),
            Uuid::now_v7(),
        )
        .await;
    ok(&answer);
    assert_eq!(
        task_assignments(&mut owner, task).await,
        before,
        "an ordered task must stay with its dispatcher until the current Codex hooks are trusted"
    );
    for launch in launches.try_iter() {
        assert!(
            launch
                .args
                .iter()
                .all(|arg| !arg.contains(TASK_TITLE) && !arg.contains(TASK_PROMPT)),
            "the Codex setup must receive neither the task nor its prompt"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_codex_task_is_held_before_any_hook_approval() {
    holds_task_until_current_hooks_are_trusted(None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_task_is_held_when_only_an_old_hook_hash_is_recorded() {
    holds_task_until_current_hooks_are_trusted(Some(("sha256:fixture-old", true))).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_task_is_held_when_the_hook_is_disabled() {
    holds_task_until_current_hooks_are_trusted(Some(("sha256:fixture-disabled", false))).await;
}
