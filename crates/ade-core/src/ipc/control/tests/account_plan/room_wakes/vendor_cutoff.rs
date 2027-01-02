use super::*;
use crate::ipc::control::tests::account_plan::extra_usage::store_program_no;

fn answer_after_reset(core: &Core, account: &Account, waiting: &Agent) {
    store_program_no(core, account, now());
    // Advance the saved stop past its reset and publish only the new window to recovery.
    under_lock(core, || {
        keep_model::window_ends(core, account, &waiting.started, 1);
        let at = now();
        account.reading_at(core, 99, at + RESET, at);
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_stopped_agent_goes_on_when_proved_off_has_room_again() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    let core = core(50);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    set_project_threshold(&core, &pair.project, 100);
    read(&core, &pair.second, 100);
    let waiting = agent(&core, &mut owner, (&pair.project, &pair.first), "waiting").await;
    at_its_limit(&core, &pair.project, &pair.first, &[&waiting]).await;
    assert_no_launch(&core);

    answer_after_reset(&core, &pair.first, &waiting);

    goes_on(&core, &waiting, &pair.first);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn proved_off_and_new_room_do_not_raise_the_agent_a_person_stopped() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    let core = core(50);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    set_project_threshold(&core, &pair.project, 100);
    read(&core, &pair.second, 100);
    let on = (pair.project.as_str(), &pair.first);
    let stopped = agent(&core, &mut owner, on, "stopped").await;
    let waiting = agent(&core, &mut owner, on, "waiting").await;
    at_its_limit(&core, &pair.project, &pair.first, &[&stopped, &waiting]).await;
    let stop = json!({
        "role_id": stopped.started["role"]["id"], "expect_generation": 1, "grace_ms": 0
    });
    ok(&owner.mutation("agent.stop", stop, Uuid::now_v7()).await);

    answer_after_reset(&core, &pair.first, &waiting);

    // An eligible neighbour goes on from the same reading, after the person's Stop.
    goes_on(&core, &waiting, &pair.first);
    assert!(wait_of(&core, &stopped).is_none());
    let tabs = owner
        .req("terminal.list", json!({"project_id": pair.project}))
        .await;
    let stopped_id = &stopped.started["terminal"]["id"];
    let tab = ok(&tabs)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| &tab["id"] == stopped_id)
        .unwrap();
    assert_eq!(tab["generation"], 1, "{tab}");
    assert_no_launch(&core);
}
