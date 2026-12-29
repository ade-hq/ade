//! A task for an idle agent, where the settings name another payer than the plan
//! (docs/contracts/accounts.md 1.7).
use super::*;
use payer_files::{Names, assert_value_stays_in, is_only_brought_back, only_brought_back};

/// Claude Code with its turn over and no open wait: only a restart brings it a task.
async fn idle_claude(core: &Core, team: &mut Team) -> (Value, Launch, Client) {
    let (worker, launch) = core
        .launch(
            &mut team.owner,
            &team.project,
            &team.claude,
            "worker",
            "worker",
        )
        .await;
    let mut peer = verified_claude(core, &worker["terminal"], &launch, false).await;
    idle(core, &mut peer, &worker["terminal"], &launch).await;
    (worker, launch, peer)
}

fn account(core: &Core, team: &Team) -> Account {
    Account {
        id: team.claude.clone(),
        home: (core.root.path().canonicalize().unwrap()).join("claude-subscription"),
        client: AccountClient::ClaudeCode,
    }
}

/// Event: the person opens the window again, and a lead gives a task to the idle agent in it. The
/// task lies there as a letter, and the lead hears so.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leads_task_starts_no_session_that_was_only_brought_back_where_another_payer_is_named() {
    for names in Names::KINDS {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut team = Team::start(&core).await;
        let (worker, _launch, _peer) = idle_claude(&core, &mut team).await;
        only_brought_back(&core, &worker["terminal"]);
        let file = names.written(&core, &account(&core, &team));
        let args = team.assignment(&worker, "For an agent brought back").await;
        let (mut lead, _) = core.capability(&team.lead_launch).await;
        let response = dispatch(&mut lead, args).await;
        println!("{names:?}: {response}");
        let result = ok(&response);
        assert!(result["queued_dispatch"].is_null(), "it is to be restarted");
        assert!(result["assignment_id"].is_string());
        assert_eq!(result["unread_dispatch"]["resume"], false);
        assert_one_letter(&core, &worker);
        core.service().mail_tick();
        assert_no_launch(&core);
        assert_value_stays_in(&file, &core, &[&response]);
    }
}

/// The controls: the same agent on the plan, and the person's own task, which puts it to work.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_task_starts_such_a_session_on_the_plan_and_wherever_the_person_gives_it() {
    for (names, by_person) in [
        (None, false),
        (Some(Names::Token), false),
        (Some(Names::Key), true),
        (Some(Names::Address), true),
    ] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut team = Team::start(&core).await;
        let (worker, launch, _peer) = idle_claude(&core, &mut team).await;
        only_brought_back(&core, &worker["terminal"]);
        if let Some(names) = names {
            names.written(&core, &account(&core, &team));
        }
        let args = team.assignment(&worker, "For an agent brought back").await;
        println!("{names:?}, by the person {by_person}");
        let response = if by_person {
            dispatch(&mut team.owner, args).await
        } else {
            let (mut lead, _) = core.capability(&team.lead_launch).await;
            dispatch(&mut lead, args).await
        };
        println!("{response}");
        launched(&core.launches, &launch.session, "the task starts it");
        let next = json!({"id": worker["terminal"]["id"], "generation": 2});
        assert_eq!(is_only_brought_back(&core, &next), !by_person);
    }
}

/// Event: a lead gives a task to an agent that a person put to work. Its restart waits for the
/// person's yes, and the card names the file.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leads_task_waits_for_the_persons_yes_where_the_settings_name_another_payer() {
    for names in Names::KINDS {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut team = Team::start(&core).await;
        let (worker, _launch, _peer) = idle_claude(&core, &mut team).await;
        let file = names.written(&core, &account(&core, &team));
        let args = team.assignment(&worker, "For a paid agent").await;
        let task = args["task_id"].clone();
        let (mut lead, _) = core.capability(&team.lead_launch).await;
        let response = dispatch(&mut lead, args).await;
        println!("{names:?}: {response}");
        assert!(ok(&response)["queued_dispatch"].is_object());
        let card = tokio::time::timeout(BOUND, async {
            loop {
                assert_no_launch(&core);
                let entry = &task_detail(&mut team.owner, &task).await["queued_dispatches"][0];
                assert_eq!(entry["state"], "queued", "{entry}");
                let listed = team.owner.req("control.approval.list", json!({})).await;
                let cards = ok(&listed)["approvals"].as_array().unwrap();
                if let Some(card) = cards.iter().find(|card| card["op"] == "task.dispatch") {
                    return card.clone();
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the person is asked");
        assert_value_stays_in(&file, &core, &[&response, &card]);
        let terms = &card["subject"]["terms"];
        if names.is_key() {
            assert_eq!(card["reasons"], json!(["api_account"]));
        } else {
            assert_eq!(card["reasons"], json!(["payer_unknown"]));
            names.is_named(&terms["paid_elsewhere"], &file);
        }
        assert_no_launch(&core);
    }
}
