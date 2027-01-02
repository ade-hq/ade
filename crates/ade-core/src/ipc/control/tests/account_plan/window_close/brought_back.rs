//! A window that is opened again only brings its agents back: nobody has asked them for anything
//! yet, and the core remembers it (docs/contracts/accounts.md 1.7).
use super::*;
use payer_files::is_only_brought_back;

/// Event: the person closes the window with an idle agent in it and opens it again the next day.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_of_a_reopened_window_is_only_brought_back_until_the_person_does_something_there()
{
    for starts in [true, false] {
        let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let worker = rests(&core, &mut owner, &pair.project, &pair.first, "worker").await;
        assert!(!is_only_brought_back(&core, &worker.terminal));
        assert_stopped(&close(&mut owner).await, &[&worker]);
        core.restart();
        let mut owner = core.owner().await;
        let launch = last_launch(&core);
        assert_resume(&launch, &pair.first, &worker.launch);
        let back = json!({"id": worker.terminal["id"], "generation": 2});
        let mut peer = verified_claude(&core, &back, &launch, true).await;
        assert!(is_only_brought_back(&core, &back), "nobody asked it");
        idle(&core, &mut peer, &back, &launch).await;
        assert!(is_only_brought_back(&core, &back), "its own words end it");

        if starts {
            let mut args = relaunch(&worker, &pair.first);
            args["expect_generation"] = json!(2);
            ok(&owner.mutation("agent.relaunch", args, Uuid::now_v7()).await);
            last_launch(&core);
            let next = json!({"id": back["id"], "generation": 3});
            assert!(!is_only_brought_back(&core, &next), "the person started it");
        } else {
            let id = back["id"].as_str().unwrap();
            core.service().pty.test_type(id, b"Go on\r");
            let prompt = json!({"hook_event_name": "UserPromptSubmit", "prompt": "Go on",
                "session_id": launch.session});
            hook(&mut peer, &back, "UserPromptSubmit", prompt).await;
            wait("the end of the mark", || {
                (!is_only_brought_back(&core, &back)).then_some(())
            })
            .await;
        }
    }
}
