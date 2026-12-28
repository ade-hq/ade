use super::super::super::super::unseen_payer::shown_terms;
use super::*;

const OFFER: &str = "confirm_unknown_limit";

async fn paid_resume() -> Resume {
    let case = Resume::new(true).await;
    credits_on(&case.account);
    case.vendor.silent.store(true, Ordering::Release);
    case
}

fn question(case: &Resume, reply: &Value, paid: bool) -> Value {
    assert_eq!(reply["ok"], false, "the resume must ask first: {reply}");
    let details = &reply["error"]["details"];
    assert_eq!(details["reason"], "vendor_limit_unknown", "{reply}");
    assert_eq!(details["account_id"], case.account.id, "{reply}");
    let offer = &details[OFFER];
    assert_eq!(offer["may_charge_extra"], paid, "{reply}");
    assert!(
        offer["offer_id"].is_string(),
        "the resume must offer a new confirmation: {reply}"
    );
    assert!(case.vendor.launches.try_recv().is_err());
    offer["offer_id"].clone()
}

fn accept(case: &Resume, offer: Value, charges: bool) -> Value {
    let mut args = case.args.clone();
    args["expect_account_id"] = json!(case.account.id);
    args[OFFER] = json!({"offer_id":offer,"confirm_extra_charge":charges});
    args
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_antigravity_resume_uses_a_persons_unknown_limit_consent_once() {
    let mut case = paid_resume().await;
    let reply = case.press().await;
    let offer = question(&case, &reply, true);
    let mut args = accept(&case, offer, true);
    args["payment_terms"] = shown_terms(&mut case.owner, &case.account).await;

    let answer = case
        .owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(
        answer["ok"], true,
        "the person's confirmed saved account starts: {answer}"
    );
    assert_account(ok(&answer), &case.account);
    case.vendor.launches.recv_timeout(BOUND).unwrap();

    let replay = case
        .owner
        .mutation("agent.relaunch", args, Uuid::now_v7())
        .await;
    assert_eq!(
        replay["ok"], false,
        "the same offer cannot start a second process: {replay}"
    );
    assert!(case.vendor.launches.try_recv().is_err());
}

async fn payment_refusal_keeps_offer(stale: bool) {
    let mut case = Resume::new(true).await;
    let earlier = if stale {
        Some(shown_terms(&mut case.owner, &case.account).await)
    } else {
        None
    };
    credits_on(&case.account);
    case.vendor.silent.store(true, Ordering::Release);
    let reply = case.press().await;
    let offer = question(&case, &reply, true);
    let shown = shown_terms(&mut case.owner, &case.account).await;
    let mut args = accept(&case, offer, true);
    if let Some(earlier) = earlier {
        assert_eq!(earlier["extra_charges"], "none");
        args["payment_terms"] = earlier;
    }
    let expected = if stale {
        "payment_terms_changed"
    } else {
        "payment_terms_required"
    };
    let refused = case
        .owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(refused["error"]["details"]["reason"], expected, "{refused}");
    assert!(case.vendor.launches.try_recv().is_err());

    args["payment_terms"] = shown;
    let started = case
        .owner
        .mutation("agent.relaunch", args, Uuid::now_v7())
        .await;
    assert_eq!(started["ok"], true, "the same offer still works: {started}");
    assert_account(ok(&started), &case.account);
    case.vendor.launches.recv_timeout(BOUND).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_payment_terms_do_not_use_up_an_unknown_limit_offer() {
    payment_refusal_keeps_offer(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn outdated_payment_terms_do_not_use_up_an_unknown_limit_offer() {
    payment_refusal_keeps_offer(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paid_antigravity_resume_requires_explicit_charge_consent() {
    let mut case = paid_resume().await;
    let reply = case.press().await;
    let offer = question(&case, &reply, true);
    let args = accept(&case, offer.clone(), false);
    let refused = case
        .owner
        .mutation("agent.relaunch", args, Uuid::now_v7())
        .await;
    assert!(
        refused["error"]["details"][OFFER]["offer_id"].is_string(),
        "the paid resume still needs explicit charge consent: {refused}"
    );
    assert_ne!(question(&case, &refused, true), offer);
}

enum Setting {
    CreditsOn,
    CloudOn,
    CreditsUnreadable,
}

async fn changed_terms(setting: Setting) {
    let mut case = paid_resume().await;
    let was_paid = !matches!(setting, Setting::CreditsOn);
    if !was_paid {
        fs::remove_file(case.account.home.join("settings.json")).unwrap();
    }
    let reply = case.press().await;
    let first = question(&case, &reply, was_paid);
    match setting {
        Setting::CreditsOn => credits_on(&case.account),
        Setting::CloudOn => {
            let config = case
                .core
                .service()
                .platform
                .paths
                .home()
                .join(".gemini/config");
            fs::create_dir_all(&config).unwrap();
            fs::write(
                config.join("config.json"),
                r#"{"userSettings":{"enableAdc":true}}"#,
            )
            .unwrap();
        }
        Setting::CreditsUnreadable => {
            fs::write(case.account.home.join("settings.json"), "not json").unwrap();
        }
    }
    let args = accept(&case, first.clone(), was_paid);
    let refused = case
        .owner
        .mutation("agent.relaunch", args, Uuid::now_v7())
        .await;
    assert!(
        refused["error"]["details"][OFFER]["offer_id"].is_string(),
        "changed Antigravity settings must get a new offer: {refused}"
    );
    assert_ne!(question(&case, &refused, true), first);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changed_antigravity_credits_reoffer_the_unknown_limit_consent() {
    changed_terms(Setting::CreditsOn).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changed_antigravity_cloud_reoffers_the_unknown_limit_consent() {
    changed_terms(Setting::CloudOn).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unreadable_antigravity_credits_reoffer_the_unknown_limit_consent() {
    changed_terms(Setting::CreditsUnreadable).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_cannot_use_a_persons_antigravity_unknown_limit_offer() {
    let mut case = paid_resume().await;
    let reply = case.press().await;
    let args = accept(&case, question(&case, &reply, true), true);
    let project = case
        .core
        .db()
        .query_row(
            "SELECT project_id FROM roles WHERE id = ?1",
            [args["role_id"].as_str().unwrap()],
            |row| row.get::<_, String>(0),
        )
        .unwrap();
    let claude = Account::register(
        &case.core,
        &mut case.owner,
        "lead",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let (_, launch) = case
        .core
        .launch(&mut case.owner, &project, &claude.id, "pm", "pm")
        .await;
    let (mut agent, _) = case.core.capability(&launch).await;
    let refused = agent.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(refused["error"]["code"], "permission_denied", "{refused}");
    assert_eq!(
        refused["error"]["details"]["reason"], "owner_only",
        "{refused}"
    );
    assert!(case.vendor.launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn task_dispatch_cannot_carry_a_persons_antigravity_unknown_limit_offer() {
    let mut case = paid_resume().await;
    let reply = case.press().await;
    let args = accept(&case, question(&case, &reply, true), true);
    let refused = case.owner.mutation(
        "task.dispatch",
        json!({
            "task_id":Uuid::now_v7(),"to":{"kind":"role","role_id":args["role_id"]},"purpose":"work",
            "expect_account_id":args["expect_account_id"],"confirm_unknown_limit":args[OFFER]
        }),
        Uuid::now_v7(),
    ).await;
    assert_eq!(refused["error"]["code"], "invalid_argument", "{refused}");
    assert!(case.vendor.launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_cannot_carry_a_persons_antigravity_unknown_limit_offer() {
    let mut case = paid_resume().await;
    let reply = case.press().await;
    let mut args = accept(&case, question(&case, &reply, true), true);
    args["recovery_revision"] = json!(1);
    let refused = case
        .owner
        .mutation("agent.relaunch", args, Uuid::now_v7())
        .await;
    assert_eq!(refused["error"]["code"], "invalid_argument", "{refused}");
    assert_eq!(
        refused["error"]["details"]["at"], "/args/confirm_unknown_limit",
        "{refused}"
    );
    assert!(case.vendor.launches.try_recv().is_err());
}
