//! An unavailable Claude usage probe cannot turn unknown extra charges into permission to start.
use super::*;
use crate::{accounts::claude_usage, wire::usage::UsageNoneWhy};

fn cannot_be_asked(case: &Case) {
    fs::write(case.own.home.join("remote-settings.json"), "{}").unwrap();
    stands(
        &case.core,
        &case.own,
        ("subscription", "unknown", Some("claude.ai")),
    );
    let shared = store(&case.core);
    let row = shared
        .lock()
        .unwrap()
        .account(&case.own.id)
        .unwrap()
        .unwrap();
    let why = if ade_platform::host_os() == ade_platform::HostOs::Windows {
        UsageNoneWhy::ClaudePlatformUnsupported
    } else {
        UsageNoneWhy::ProbeNotEligible
    };
    assert_eq!(claude_usage::unaskable(&row), Some(why));
    println!("Claude usage probe unavailable: {why:?}");
}

async fn still_unknown(case: &Case, owner: &mut Client) {
    let found = owner.req("account.list", json!({})).await;
    let account = ok(&found)["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == case.own.id)
        .unwrap();
    assert_eq!(account["kind"], "subscription", "{account}");
    assert_eq!(account["overage"], "unknown", "{account}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_charges_when_claude_cannot_be_asked_block_unpressed_starts() {
    let mut case = Case::new(AccountClient::ClaudeCode).await;
    let mut lead = case.lead().await;
    plan(&case.core, &case.project, &[(&case.own, None)], &[], false);

    // Queue the next task while this generation is still busy and the account can be used.
    let started = start(&mut case.owner, &case.project, "worker").await;
    let started = ok(&started);
    assert_account(started, &case.own);
    let terminal = &started["terminal"];
    let launch = case.launched();
    let mut peer = verified_claude(&case.core, terminal, &launch, false).await;
    let (mut worker, _) = case.core.capability(&launch).await;
    let task = json!({"project_id":case.project, "kind":"research", "title":"Count the rows"});
    let created = lead.mutation("task.create", task, Uuid::now_v7()).await;
    let task = &ok(&created)["task"]["id"];
    let dispatch = json!({"task_id":task, "purpose":"work",
        "to":{"kind":"role", "role_id":started["role"]["id"]}});
    ok(&lead
        .mutation("task.dispatch", dispatch.clone(), Uuid::now_v7())
        .await);
    let report = json!({"task_id":task, "result":"ready", "summary":"Ready", "report":"Two rows"});
    ok(&worker.mutation("task.return", report, Uuid::now_v7()).await);
    let queued = lead
        .mutation("task.dispatch", dispatch, Uuid::now_v7())
        .await;
    assert_eq!(
        ok(&queued)["queued_dispatch"]["state"],
        "queued",
        "{queued}"
    );

    cannot_be_asked(&case);
    let answer = start(&mut lead, &case.project, "another").await;
    assert_eq!(answer["ok"], false, "the unpressed plan start: {answer}");
    assert!(answer["result"]["terminal"].is_null(), "{answer}");

    let stop = json!({"hook_event_name":"Stop", "session_id":launch.session});
    hook(&mut peer, terminal, "Stop", stop).await;
    report_idle(&mut peer, terminal, &launch).await;
    let (state, reason, error) = wait("the queued task's decision", || {
        let (state, reason, error) = queue(&case);
        (state != "queued" || reason.as_deref() == Some("approval_pending"))
            .then_some((state, reason, error))
    })
    .await;
    assert!(
        state == "refused" || reason.as_deref() == Some("approval_pending"),
        "the unpressed queue was admitted: {state}, {reason:?}, {error}"
    );
    case.nobody_launched();
    assert!(terminal_generation(&case.core, terminal, 2).is_none());
    still_unknown(&case, &mut case.core.owner().await).await;

    // A separate generation is eligible for return after a restart while its account is free.
    let mut case = Case::new(AccountClient::ClaudeCode).await;
    let Working { started, peer, .. } = case.working().await;
    reboot_policy(&mut case.owner, &started).await;
    cannot_be_asked(&case);
    drop(peer);
    case.core.restart();
    let mut owner = case.core.owner().await;
    let refused = wait_recovery(&mut owner, &case.project, &started, "failed").await;
    assert_eq!(refused["reason"], "metered", "{refused}");
    case.nobody_launched();
    assert!(terminal_generation(&case.core, &started["terminal"], 2).is_none());
    still_unknown(&case, &mut owner).await;
}
