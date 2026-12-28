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

/// The approval must be about charges on the same subscription.
async fn overage_approval(case: &mut Case, op: &str, id: Option<&str>) -> Value {
    let list = case.owner.req("control.approval.list", json!({})).await;
    let cards: Vec<_> = ok(&list)["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|card| card["op"] == op && id.is_none_or(|id| card["id"] == id))
        .collect();
    assert_eq!(cards.len(), 1, "{list}");
    let card = cards[0];
    assert_eq!(card["reasons"], json!(["overage_account"]), "{card}");
    let terms = &card["subject"]["terms"];
    assert_eq!(terms["account_id"], case.own.id, "{card}");
    assert_eq!(terms["overage"], "unknown", "{card}");
    card.clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_charges_keep_the_lead_from_starting_by_the_plan() {
    let mut case = Case::new(AccountClient::ClaudeCode).await;
    let mut lead = case.lead().await;
    plan(&case.core, &case.project, &[(&case.own, None)], &[], false);

    cannot_be_asked(&case);
    let answer = start(&mut lead, &case.project, "another").await;
    println!("Unpressed plan answer: {answer}");
    let error = &answer["error"];
    match error["code"].as_str() {
        Some("no_account") => {
            let candidates = error["details"]["candidates"].as_array().unwrap();
            assert!(
                candidates.iter().any(|candidate| {
                    candidate["account_id"] == case.own.id
                        && candidate["reasons"] == json!(["metered"])
                }),
                "the plan refused for something other than extra charges: {answer}"
            );
        }
        Some("approval_required") => {
            assert_eq!(
                error["details"]["reasons"],
                json!(["overage_account"]),
                "{answer}"
            );
            let id = error["details"]["approval_id"].as_str().unwrap();
            let card = overage_approval(&mut case, "agent.start", Some(id)).await;
            println!("Unpressed plan approval: {card}");
        }
        _ => panic!("the plan start lost its extra-charge refusal: {answer}"),
    }
    case.nobody_launched();
    still_unknown(&case, &mut case.core.owner().await).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_charges_keep_the_queued_task_from_starting_its_worker() {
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
    let stop = json!({"hook_event_name":"Stop", "session_id":launch.session});
    hook(&mut peer, terminal, "Stop", stop).await;
    report_idle(&mut peer, terminal, &launch).await;
    let (state, reason, error) = wait("the queued task's decision", || {
        let (state, reason, error) = queue(&case);
        (state != "queued" || reason.as_deref() == Some("approval_pending"))
            .then_some((state, reason, error))
    })
    .await;
    println!("Queued task decision: {state}, {reason:?}, {error}");
    match (state.as_str(), reason.as_deref(), error["code"].as_str()) {
        ("queued", Some("approval_pending"), None) => {
            let card = overage_approval(&mut case, "task.dispatch", None).await;
            println!("Queued task approval: {card}");
        }
        ("refused", _, Some("metered_target")) => {
            assert_eq!(error["details"]["account_id"], case.own.id, "{error}");
            assert!(error["details"]["no_plan"].is_null(), "{error}");
        }
        _ => panic!("the queued task lost its extra-charge refusal: {state}, {reason:?}, {error}"),
    }
    case.nobody_launched();
    assert!(terminal_generation(&case.core, terminal, 2).is_none());
    still_unknown(&case, &mut case.core.owner().await).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_charges_keep_recovery_from_starting_after_a_reboot() {
    let mut case = Case::new(AccountClient::ClaudeCode).await;
    let Working { started, peer, .. } = case.working().await;
    reboot_policy(&mut case.owner, &started).await;
    cannot_be_asked(&case);
    drop(peer);
    case.core.restart();
    let mut owner = case.core.owner().await;
    let began = Instant::now();
    let decided = loop {
        let response = owner
            .req("role.list", json!({"project_id":case.project}))
            .await;
        let role = ok(&response)["roles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|role| role["id"] == started["role"]["id"])
            .unwrap();
        let last = &role["recovery"]["last"];
        if last["outcome"] == "failed" || role["control"]["launch"]["generation"] == 2 {
            break role.clone();
        }
        assert!(
            began.elapsed() < BOUND,
            "the reboot gave no decision: {role}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let last = &decided["recovery"]["last"];
    println!("Reboot decision: {decided}");
    assert_eq!(
        (last["outcome"].as_str(), last["reason"].as_str()),
        (Some("failed"), Some("extra_charges_unchecked")),
        "the reboot recovery lost its extra-charge refusal: {decided}"
    );
    case.nobody_launched();
    assert!(terminal_generation(&case.core, &started["terminal"], 2).is_none());
    still_unknown(&case, &mut owner).await;
}

/// The core starts again where nobody can ask for the limits, extra charges are not ruled out and an
/// agent of the account stands at a limit without a reset. No agent comes back by itself, and a
/// person's press with the terms that it showed starts one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_brings_nobody_back_and_a_press_with_the_shown_terms_starts_one() {
    const OFFER: &str = "confirm_unknown_limit";
    let mut case = Case::new(AccountClient::ClaudeCode).await;
    let role = case.working().await;
    reboot_policy(&mut case.owner, &role.started).await;
    let other = start(&mut case.owner, &case.project, "other").await;
    let (other, launch) = (ok(&other)["terminal"].clone(), case.launched());
    let mut peer = verified_claude(&case.core, &other, &launch, false).await;
    let prompt = json!({"hook_event_name":"UserPromptSubmit", "session_id":launch.session,
        "prompt":"Work"});
    hook(&mut peer, &other, "UserPromptSubmit", prompt).await;
    let failure = json!({"hook_event_name":"StopFailure", "session_id":launch.session,
        "error":"rate_limit"});
    hook(&mut peer, &other, "StopFailure", failure).await;
    wait("the stop without a reset", || {
        (adapter(&case.core, &other)?["binding"]["state"] == "at_limit").then_some(())
    })
    .await;
    let row = ("subscription", "unknown", Some("claude.ai"));
    case.without_numbers(row, Some("claude.ai")).await;
    cannot_be_asked(&case);
    case.core.restart();
    let mut owner = case.core.owner().await;
    let id = role.started["role"]["id"].as_str().unwrap();
    let last = wait_recovery(&mut owner, &case.project, &role.started, "failed").await;
    println!("ADE1105 after the restart: {last}");
    assert_eq!(last["reason"], "extra_charges_unchecked", "{last}");
    case.nobody_launched();
    for terminal in [role.terminal(), &other] {
        assert!(terminal_generation(&case.core, terminal, 2).is_none());
    }

    let mut args = json!({"role_id":id, "expect_generation":1, "grace_ms":0, "session":"resume"});
    let asked = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    println!("ADE1105 the press after the restart: {asked}");
    assert_eq!(asked["ok"], false, "started without a question: {asked}");
    case.nobody_launched();
    let offer = &asked["error"]["details"][OFFER];
    assert_eq!(offer["may_charge_extra"], true, "{asked}");
    args[OFFER] = json!({"offer_id":offer["offer_id"], "confirm_extra_charge":true});
    args["expect_account_id"] = json!(case.own.id);
    let started = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(started["ok"], true, "a fair yes was refused: {started}");
    assert_account(ok(&started), &case.own);
    assert_eq!(case.launched().session, role.launch.session);
    case.nobody_launched();
    assert!(terminal_generation(&case.core, role.terminal(), 2).is_some());
}
