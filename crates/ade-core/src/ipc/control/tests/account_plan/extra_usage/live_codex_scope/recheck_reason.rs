use super::*;

const SECOND_PRO: ChatGpt = ChatGpt {
    plan: "pro",
    ..SECOND
};
const FIRST_PRO: ChatGpt = ChatGpt {
    plan: "pro",
    ..FIRST
};

fn reason(account: &Value) -> Option<&str> {
    account
        .get("extra_charges")
        .and_then(|charges| charges.get("recheck_reason"))
        .and_then(Value::as_str)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_sign_in_explains_why_codex_asks_again_after_restart() {
    recheck(SECOND, Some("sign_in_changed")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_plan_explains_why_codex_asks_again() {
    recheck(FIRST_PRO, Some("plan_changed")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_sign_in_takes_precedence_when_the_plan_changes_too() {
    recheck(SECOND_PRO, Some("sign_in_changed")).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_charge_question_has_no_recheck_reason_when_codex_changes_sign_in() {
    recheck(SECOND_PRO, None).await;
}

async fn recheck(next: ChatGpt, expected: Option<&str>) {
    let mut core = core();
    let vendor = fake_vendor(&core, FIRST);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let source = Account::create_codex(&mut owner, "source").await;
    let target = Account::create_codex(&mut owner, "target").await;
    target.catalogue(&["gpt-6.2-sol"]);
    trust_hooks(&core, &target);
    plan(&core, &project, &[(&target, None)], &[], true);
    ok(&owner
        .req("account.check_sign_in", json!({"account_id":target.id}))
        .await);
    read(&mut owner, &target).await;
    let answer = if expected.is_some() {
        "none"
    } else {
        "unknown"
    };
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":target.id,"overage":answer}),
        )
        .await);
    let before = listed(&mut owner, &target).await;
    assert_eq!(before["sign_in"]["identity"], json!(FIRST.email));
    assert_eq!(before["overage"], answer);
    assert_eq!(reason(&before), None);

    *vendor.status.lock().unwrap() = Status::ChatGpt(next);
    let reads_before = vendor.sign_in_reads.load(Ordering::SeqCst);
    let refused = check(&core, Road::MoveByCore, &project, &source, &target)
        .await
        .unwrap_err();
    assert_eq!(refused.code, ErrorCode::MeteredTarget);
    assert!(vendor.sign_in_reads.load(Ordering::SeqCst) > reads_before);
    assert!(vendor.launches.try_recv().is_err());
    let after = listed(&mut owner, &target).await;
    assert_eq!(after["sign_in"]["identity"], json!(next.email));
    assert_eq!(after["sign_in"]["plan"], next.plan);
    assert_eq!(after["overage"], "unknown");
    assert_eq!(
        reason(&after),
        expected,
        "only a retired answer must say why the charge question returned"
    );
    let Some(expected) = expected else {
        return;
    };
    drop(owner);
    core.restart();
    let mut owner = core.owner().await;
    let restarted = listed(&mut owner, &target).await;
    assert_eq!(
        reason(&restarted),
        Some(expected),
        "the charge recheck reason must survive a core restart"
    );

    ok(&owner
        .req(
            "account.update",
            json!({"account_id":target.id,"overage":"none"}),
        )
        .await);
    let renewed = listed(&mut owner, &target).await;
    assert_eq!(renewed["overage"], "none");
    assert_eq!(reason(&renewed), None, "a new answer clears the reason");
}
