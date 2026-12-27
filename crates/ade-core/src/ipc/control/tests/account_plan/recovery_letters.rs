use super::*;
use crate::wire::agents::AdapterNote;

const REBOOT: &str =
    "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n";
const CONTEXT: &str = "A new session was started and given the context. The previous one is kept.";

fn recovery_core() -> Core {
    Core::start_fixture(
        FakeContainment::Cgroup,
        REBOOT,
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unresumable_session_restarts_fresh_and_tells_the_pm() {
    let mut core = recovery_core();
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (pm, _) = core
        .launch(&mut owner, &pair.project, &pair.first.id, "pm", "pm")
        .await;
    let (worker, source) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let terminal = &worker["terminal"];
    let initial = verified_claude(&core, terminal, &source, false).await;
    reboot_policy(&mut owner, &worker).await;

    // Keep the readable conversation and verified session ID, but give the old
    // adapter the program-version refusal that prevents an exact resume.
    {
        let shared = core.service().store_handle().unwrap();
        let mut store = shared.lock().unwrap();
        let id = terminal["id"].as_str().unwrap();
        let generation = terminal["generation"].as_u64().unwrap();
        let mut adapter = store.claude_generation(id, generation).unwrap().unwrap();
        adapter.binding.notes.push(AdapterNote::UnsupportedVersion);
        store.save_claude(id, &adapter).unwrap();
    }
    let record = transcript(&source);
    let original = fs::read(&record).unwrap();
    drop(initial);
    drop(owner);
    core.restart();

    let new = last_launch(&core);
    assert_home(&new, &pair.second);
    assert_ne!(
        new.session, source.session,
        "recovery must open a new session"
    );
    assert!(
        !new.args.iter().any(|arg| arg == "--resume"),
        "a new session must not pass --resume"
    );
    let current = json!({"id":terminal["id"], "generation":2});
    let _proof = verified_claude(&core, &current, &new, false).await;
    let mut owner = core.owner().await;
    let last = wait_recovery(&mut owner, &pair.project, &worker, "recovered").await;
    let letter = pm_letter(&core, &worker, &pm);
    assert!(
        letter.contains("The previous conversation could not be continued.")
            && letter.contains(CONTEXT)
            && !letter.contains("resumed its session"),
        "the PM letter must say that recovery started a new session: {letter}"
    );
    assert_fresh(
        &mut owner,
        &worker,
        &last,
        &new,
        Value::Null,
        "The previous conversation could not be continued.",
    )
    .await;
    assert_eq!(fs::read(record).unwrap(), original);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_that_switches_programs_tells_the_pm_and_the_new_agent() {
    let mut core = recovery_core();
    pack_git(&core, true);
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (pm, _) = core
        .launch(&mut owner, &pair.project, &pair.first.id, "pm", "pm")
        .await;
    let (worker, source) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let terminal = &worker["terminal"];
    let initial = verified_claude(&core, terminal, &source, false).await;
    let record = transcript(&source);
    let original = fs::read(&record).unwrap();
    let codex = Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
    codex.catalogue(&["gpt-6.2-sol"]);
    codex.reading(&core, 20, now() + FIVE_HOURS);
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&codex, None)],
        &[],
        true,
    );
    reboot_policy(&mut owner, &worker).await;
    pair.first.reading(&core, 100, now() + FIVE_HOURS);
    drop(initial);
    drop(owner);
    core.restart();

    let launch = launches
        .recv_timeout(BOUND)
        .expect("the Codex handover started");
    assert_eq!(
        launch.env.get(OsStr::new("CODEX_HOME")),
        Some(codex.home.as_os_str())
    );
    assert_ne!(launch.session, source.session);
    assert!(
        !launch
            .args
            .iter()
            .any(|arg| matches!(arg.as_str(), "resume" | "--resume"))
    );
    let current = json!({"id":terminal["id"], "generation":2});
    prove_codex(&core, &current, &launch, false).await;
    let mut owner = core.owner().await;
    let last = wait_recovery(&mut owner, &pair.project, &worker, "recovered").await;
    let first = "The previous conversation was not continued when the agent switched to Codex.";
    assert_eq!(
        pm_letter(&core, &worker, &pm),
        format!("worker: {first} {CONTEXT}")
    );
    assert_fresh(&mut owner, &worker, &last, &launch, json!("codex"), first).await;
    assert_eq!(fs::read(record).unwrap(), original);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovering_the_same_session_keeps_the_resume_letter() {
    same_session(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_episode_without_launch_detail_makes_no_claim_about_the_session() {
    same_session(true).await;
}

async fn same_session(without_detail: bool) {
    let mut core = recovery_core();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (pm, _) = core
        .launch(&mut owner, &pair.project, &pair.first.id, "pm", "pm")
        .await;
    let (worker, source) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let terminal = &worker["terminal"];
    let initial = verified_claude(&core, terminal, &source, false).await;
    reboot_policy(&mut owner, &worker).await;
    pair.first.reading(&core, 100, now() + FIVE_HOURS);
    drop(initial);
    drop(owner);
    core.restart();

    let next = last_launch(&core);
    assert_resume(&next, &pair.second, &source);
    let line = format!("{} {}", restart_line(&core), open_wait::addition(&core));
    assert_eq!(first_message(&next), Some(line.as_str()));
    let current = json!({"id":terminal["id"], "generation":2});
    if without_detail {
        let shared = core.service().store_handle().unwrap();
        let _store = shared.lock().unwrap();
        assert_eq!(core.db().execute(
            "UPDATE recovery_episodes SET reason = NULL WHERE role_id = ?1 AND closed_at IS NULL",
            [worker["role"]["id"].as_str().unwrap()],
        ).unwrap(), 1);
    }
    let _proof = verified_claude(&core, &current, &next, true).await;
    let mut owner = core.owner().await;
    let last = wait_recovery(&mut owner, &pair.project, &worker, "recovered").await;
    assert!(last.get("fresh_session").is_none());
    assert!(last["reason"].is_null());
    let history = recovered_history(&mut owner, &worker).await;
    assert!(history.get("fresh_session").is_none());
    let expected = if without_detail {
        "worker was recovered after a reboot or core restart."
    } else {
        "worker was recovered after a reboot or core restart and resumed its session."
    };
    assert_eq!(pm_letter(&core, &worker, &pm), expected);
}

async fn assert_fresh(
    owner: &mut Client,
    worker: &Value,
    last: &Value,
    launch: &Launch,
    switched_to: Value,
    first: &str,
) {
    let note = format!("{first} {CONTEXT}");
    assert!(first_message(launch).unwrap().contains(&note));
    assert_eq!(last["fresh_session"], json!({"switched_to":switched_to}));
    assert_eq!(last["replacement_generation"], 2);
    let history = recovered_history(owner, worker).await;
    assert_eq!(history["fresh_session"], last["fresh_session"]);
    assert_eq!(history["to_generation"], last["replacement_generation"]);
}

async fn recovered_history(owner: &mut Client, worker: &Value) -> Value {
    let response = owner
        .req(
            "role.recovery.history",
            json!({"role_id":worker["role"]["id"]}),
        )
        .await;
    let entries = ok(&response)["entries"].as_array().unwrap();
    assert!(!entries.iter().any(|entry| entry["kind"] == "owner_notice"));
    entries
        .iter()
        .find(|entry| entry["kind"] == "recovered")
        .unwrap()
        .clone()
}

fn pm_letter(core: &Core, worker: &Value, pm: &Value) -> String {
    core.db()
        .query_row(
            "SELECT messages.text FROM recovery_episodes
             JOIN messages ON messages.id = recovery_episodes.mail_id
             WHERE recovery_episodes.role_id = ?1 AND messages.to_role_id = ?2",
            params![worker["role"]["id"].as_str(), pm["role"]["id"].as_str()],
            |row| row.get(0),
        )
        .expect("the recovered worker's letter reached the PM")
}
