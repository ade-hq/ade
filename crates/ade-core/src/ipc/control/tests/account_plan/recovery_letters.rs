use super::*;
use crate::wire::agents::AdapterNote;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unresumable_session_restarts_fresh_and_tells_the_pm() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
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
    wait_recovery(&mut owner, &pair.project, &worker, "recovered").await;

    let letter: String = core
        .db()
        .query_row(
            "SELECT messages.text FROM recovery_episodes
             JOIN messages ON messages.id = recovery_episodes.mail_id
             WHERE recovery_episodes.role_id = ?1 AND messages.to_role_id = ?2",
            params![worker["role"]["id"].as_str(), pm["role"]["id"].as_str()],
            |row| row.get(0),
        )
        .expect("the recovered worker's letter reached the PM");
    assert!(
        letter.contains("The previous conversation could not be continued.")
            && letter.contains("A new session was started and given the context.")
            && !letter.contains("resumed its session"),
        "the PM letter must say that recovery started a new session: {letter}"
    );
}
