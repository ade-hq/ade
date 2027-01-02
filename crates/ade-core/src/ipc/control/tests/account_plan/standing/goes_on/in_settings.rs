//! The same where the settings name another payer than the plan (docs/contracts/accounts.md 1.7).
use super::*;
use payer_files::{Names, assert_value_stays_in, is_only_brought_back, only_brought_back};

/// Event: the agent comes back after a restart of adehq, and before it is ready the person puts
/// another payer into the settings. The line that sends it on is not written.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_came_back_gets_no_line_where_the_settings_name_another_payer_by_then() {
    if !require_probe() {
        return;
    }
    for names in Names::KINDS {
        let (mut core, _vendor, mut owner, pair) = fixture().await;
        let Some(dialogue) = Dialogue::install(&core).await else {
            return;
        };
        let reset = now() + 60 * MINUTE;
        let client = Stays::install(&mut core, (30, reset), Told::Undated);
        let args = json!({
            "project_id": pair.project, "client": "claude_code", "managed": true,
            "role": {"key": "dev", "title": "dev"}, "cwd": {"kind": "project"},
            "control": {"set": "worker"},
        });
        let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        let started = ok(&response).clone();
        let launch = dialogue.launch();
        let terminal = started["terminal"].clone();
        let peer = verified_claude(&core, &terminal, &launch, false).await;
        let mut role = Role {
            id: started["role"]["id"].clone(),
            terminal,
            launch,
            peer,
        };
        allow(&mut owner, &role, "ade", &["reboot"], 0).await;
        let prompt = json!({"prompt": "Fix the build"});
        role.reports("UserPromptSubmit", prompt).await;
        wait("the turn", || {
            (role.state(&core) == "running").then_some(())
        })
        .await;

        let change = |db: &Connection| old_figures(db, &pair.first, reset);
        let _owner = restarts_after(&mut core, change).await;
        let next = dialogue.launch();
        assert_resume(&next, &pair.first, &role.launch);
        let file = names.written(&core, &pair.first);
        role.terminal["generation"] = json!(2);
        let _peer = verified_claude(&core, &role.terminal, &next, true).await;
        println!("{names:?}");
        decided(&core, &role, &["account"]).await;
        assert_eq!(dialogue.told(), 0, "{names:?}");
        assert_value_stays_in(&file, &core, &[]);
        client.leaves(&core);
    }
}

/// Event: the window was opened again, nobody has written to its agent, and adehq is restarted. The
/// recovery is no person, so the agent is still one that was only brought back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_was_only_brought_back_stays_so_over_a_restart_of_adehq() {
    if !require_probe() {
        return;
    }
    for marked in [true, false] {
        let (mut core, _vendor, mut owner, pair) = fixture().await;
        let reset = now() + 60 * MINUTE;
        let client = Stays::install(&mut core, (30, reset), Told::Undated);
        let on = (pair.project.as_str(), &pair.first);
        let role = idle_role(&core, &mut owner, on, "one", &["reboot"]).await;
        if marked {
            only_brought_back(&core, &role.terminal);
        }
        let change = |db: &Connection| old_figures(db, &pair.first, reset);
        let _owner = restarts_after(&mut core, change).await;
        let (_, back) = comes_back(&core, &[role]).await;
        assert_eq!(is_only_brought_back(&core, &back.terminal), marked);
        client.leaves(&core);
    }
}
