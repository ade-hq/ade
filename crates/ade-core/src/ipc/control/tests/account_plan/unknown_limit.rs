//! A person's press can answer an unknown vendor gate without granting authority to another start.
use super::*;

const OFFER: &str = "confirm_unknown_limit";

struct Case {
    core: Core,
    owner: Client,
    project: String,
    launches: mpsc::Receiver<Launch>,
    reads: Arc<AtomicUsize>,
}

impl Case {
    async fn new() -> Self {
        let core = Core::start(FakeContainment::Cgroup);
        let reads = Arc::new(AtomicUsize::new(0));
        let observed = reads.clone();
        let launches = fake_codex_with_requests(&core, move |_, method| {
            if method == "account/rateLimits/read" {
                observed.fetch_add(1, Ordering::SeqCst);
            }
        });
        let owner = core.owner().await;
        let project = core.project("team");
        Self {
            core,
            owner,
            project,
            launches,
            reads,
        }
    }

    async fn account(&mut self, name: &str) -> Account {
        let account = Account::create_codex(&mut self.owner, name).await;
        account.catalogue(&["gpt-6.2-sol"]);
        account
    }

    fn unknown(&self, account: &Account) {
        let at = now() - 60 * 60 * 1000;
        account.reading_at(&self.core, 20, at + FIVE_HOURS, at);
        fs::write(account.home.join(TELLS_NO_LIMITS), []).unwrap();
    }

    fn plan(&self, primary: &[(&Account, Option<u8>)]) {
        plan(&self.core, &self.project, primary, &[], false);
    }

    fn args(&self, role: &str, account: Option<&Account>) -> Value {
        let mut args = json!({
            "project_id": self.project, "role": {"key": role, "title": role},
            "client": "codex", "client_chosen": true, "model": "gpt-6.2-sol", "effort": "high",
            "cwd": {"kind": "project"}, "control": {"set": "worker"},
        });
        if let Some(account) = account {
            args["account_id"] = json!(account.id);
        }
        args
    }

    async fn press(&mut self, op: &str, args: &Value) -> Value {
        self.owner.mutation(op, args.clone(), Uuid::now_v7()).await
    }

    fn offered(&self, response: &Value, account: &Account) -> Value {
        let refused = &response["error"];
        let details = &refused["details"];
        assert_eq!(refused["admitted"], false, "{response}");
        assert_eq!(details["account_id"], account.id, "{response}");
        let reason = details["reason"].as_str();
        if refused["code"] == "no_account" {
            assert_eq!(reason, Some("no_eligible_option"), "{response}");
        } else {
            assert!(
                matches!(
                    reason,
                    Some("vendor_limit_unknown") | Some("restore_limit") | Some("metered") | None
                ),
                "{response}"
            );
        }
        assert!(
            self.launches
                .recv_timeout(Duration::from_millis(100))
                .is_err(),
            "a question must leave the generation untouched"
        );
        let offer = &details[OFFER];
        assert!(
            offer["offer_id"].is_string(),
            "the core must issue an offer: {response}"
        );
        assert_eq!(offer["may_charge_extra"], true, "{response}");
        offer["offer_id"].clone()
    }

    fn started(&self, response: &Value, account: &Account) -> Launch {
        assert_account(ok(response), account);
        let launch = self
            .launches
            .recv_timeout(BOUND)
            .expect("the confirmed generation");
        assert_eq!(
            launch.env.get(OsStr::new("CODEX_HOME")),
            Some(account.home.as_os_str())
        );
        launch
    }
}

fn consent(args: &Value, account: &Account, id: Value) -> Value {
    let mut args = args.clone();
    args["expect_account_id"] = json!(account.id);
    args.as_object_mut().unwrap().remove("by_plan");
    args[OFFER] = json!({"offer_id":id, "confirm_extra_charge":true});
    args
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_named_unknown_limit_asks_once_and_binds_the_consent_to_one_start() {
    let mut case = Case::new().await;
    let account = case.account("work").await;
    case.plan(&[(&account, None)]);
    case.unknown(&account);
    let args = case.args("worker", Some(&account));
    let reads = case.reads.load(Ordering::SeqCst);
    let question = case.press("agent.start", &args).await;
    let id = case.offered(&question, &account);
    assert_eq!(case.reads.load(Ordering::SeqCst) - reads, 1);

    let foreign = consent(&case.args("another", Some(&account)), &account, id.clone());
    let refused = case.press("agent.start", &foreign).await;
    assert_eq!(
        refused["ok"], false,
        "a foreign operation must get its own question: {refused}"
    );
    assert_ne!(
        case.offered(&refused, &account),
        id,
        "another role gets its own question"
    );

    let accepted = consent(&args, &account, id);
    let result = case.press("agent.start", &accepted).await;
    case.started(&result, &account);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_limit_offer_is_replaced_after_a_term_change_and_cannot_be_replayed() {
    let mut case = Case::new().await;
    let account = case.account("work").await;
    case.plan(&[(&account, None)]);
    case.unknown(&account);
    let args = case.args("worker", Some(&account));
    let question = case.press("agent.start", &args).await;
    let first = case.offered(&question, &account);

    ok(&case
        .owner
        .req(
            "account.update",
            json!({"account_id":account.id,"label":"Renamed"}),
        )
        .await);
    let stale = case
        .press("agent.start", &consent(&args, &account, first.clone()))
        .await;
    assert_eq!(
        stale["ok"], false,
        "changed account terms must get a new question: {stale}"
    );
    let second = case.offered(&stale, &account);
    assert_ne!(first, second);
    assert_eq!(stale["error"]["details"][OFFER]["account_name"], "Renamed");
    let accepted = consent(&args, &account, second.clone());
    let started = case.press("agent.start", &accepted).await;
    case.started(&started, &account);

    let terminal = &ok(&started)["terminal"];
    let stopped = case.press("agent.stop", &stop(ok(&started))).await;
    ok(&stopped);
    wait("the confirmed generation ends", || {
        terminal_generation(&case.core, terminal, 1)
            .is_none()
            .then_some(())
    })
    .await;
    let replayed = case.press("agent.start", &accepted).await;
    assert_ne!(case.offered(&replayed, &account), second);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_offers_one_unknown_account_and_leaves_several_to_the_picker() {
    let mut case = Case::new().await;
    let first = case.account("first").await;
    let second = case.account("second").await;
    case.unknown(&first);
    case.unknown(&second);

    let mut args = case.args("planned", None);
    args["by_plan"] = json!(true);
    case.plan(&[(&first, None), (&second, None)]);
    let many = case.press("agent.start", &args).await;
    assert_eq!(many["error"]["code"], "no_account", "{many}");
    assert_eq!(
        many["error"]["details"]["choose_full_account"], true,
        "{many}"
    );
    assert!(many["error"]["details"][OFFER].is_null(), "{many}");
    assert!(
        case.launches
            .recv_timeout(Duration::from_millis(100))
            .is_err()
    );

    case.plan(&[(&first, None)]);
    let question = case.press("agent.start", &args).await;
    assert_eq!(question["error"]["code"], "no_account", "{question}");
    assert_eq!(
        question["error"]["details"]["candidates"][0]["reasons"],
        json!(["vendor_limit_unknown", "limits_unknown"]),
        "{question}"
    );
    let id = case.offered(&question, &first);
    args["account_id"] = json!(first.id);
    let started = case.press("agent.start", &consent(&args, &first, id)).await;
    case.started(&started, &first);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_vendor_limit_can_be_confirmed_for_a_resume_or_a_new_session() {
    let mut case = Case::new().await;
    let account = case.account("work").await;
    case.unknown(&account);
    let args = case.args("worker", Some(&account));
    let first = case.press("agent.start", &args).await;
    let launch = case.started(&first, &account);
    write_codex_rollout(&account, &launch);
    let terminal = &ok(&first)["terminal"];
    prove_codex(&case.core, terminal, &launch, false).await;
    wait("the saved session is resumable", || {
        (adapter(&case.core, terminal)?["binding"]["session"]["resumable"] == true).then_some(())
    })
    .await;
    let ended = case.press("agent.stop", &stop(ok(&first))).await;
    ok(&ended);
    wait("the original session ends", || {
        terminal_generation(&case.core, terminal, 1)
            .is_none()
            .then_some(())
    })
    .await;
    case.plan(&[(&account, None)]);
    case.unknown(&account);

    let mut args = stop(ok(&first));
    args["session"] = json!("resume");
    let question = case.press("agent.relaunch", &args).await;
    let id = case.offered(&question, &account);
    let resumed = case
        .press("agent.relaunch", &consent(&args, &account, id))
        .await;
    let rejoined = case.started(&resumed, &account);
    assert_eq!(rejoined.session, launch.session);

    let mut args = stop(ok(&resumed));
    args["session"] = json!("new");
    args["account_id"] = json!(account.id);
    args["client"] = json!("codex");
    let question = case.press("agent.relaunch", &args).await;
    let id = case.offered(&question, &account);
    let replaced = case
        .press("agent.relaunch", &consent(&args, &account, id))
        .await;
    assert_ne!(case.started(&replaced, &account).session, launch.session);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_limit_offer_does_not_waive_a_ceiling_or_allow_an_agent_to_consent() {
    let mut case = Case::new().await;
    let account = case.account("work").await;
    let other = Account::register(
        &case.core,
        &mut case.owner,
        "lead-home",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    case.core
        .launch(&mut case.owner, &case.project, &other.id, "pm", "pm")
        .await;
    let (_, process) = case
        .core
        .launch(&mut case.owner, &case.project, &other.id, "lead", "lead")
        .await;
    let (mut agent, _) = case.core.capability(&process).await;
    case.plan(&[(&account, None)]);
    case.unknown(&account);

    let args = case.args("worker", Some(&account));
    let unanswered = agent
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    assert!(unanswered["error"].is_object(), "{unanswered}");
    assert!(
        unanswered["error"]["details"][OFFER].is_null(),
        "{unanswered}"
    );

    let question = case.press("agent.start", &args).await;
    let id = case.offered(&question, &account);
    let confirmed = consent(&args, &account, id);
    let refused = agent
        .mutation("agent.start", confirmed.clone(), Uuid::now_v7())
        .await;
    assert_eq!(refused["error"]["code"], "permission_denied", "{refused}");

    let updated = case
        .owner
        .req(
            "account.update",
            json!({
                "account_id":account.id,"limit_ceiling_percent":50,
            }),
        )
        .await;
    ok(&updated);
    case.core
        .db()
        .execute(
            "DELETE FROM account_readings WHERE account_id = ?1",
            [&account.id],
        )
        .unwrap();
    let refused = case.press("agent.start", &confirmed).await;
    assert_eq!(
        refused["error"]["details"]["reason"], "ceiling_unknown",
        "{refused}"
    );
    assert!(refused["error"]["details"][OFFER].is_null(), "{refused}");
    assert!(
        case.launches
            .recv_timeout(Duration::from_millis(100))
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_core_restart_requires_another_unknown_limit_question() {
    let mut case = Case::new().await;
    let account = case.account("work").await;
    case.plan(&[(&account, None)]);
    case.unknown(&account);
    let args = case.args("worker", Some(&account));
    let question = case.press("agent.start", &args).await;
    let first = case.offered(&question, &account);
    case.core.restart();
    case.owner = case.core.owner().await;
    let old = case
        .press("agent.start", &consent(&args, &account, first.clone()))
        .await;
    assert_ne!(case.offered(&old, &account), first);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_limit_yes_alone_does_not_allow_possible_extra_charges() {
    let mut case = Case::new().await;
    let account = case.account("work").await;
    case.plan(&[(&account, None)]);
    case.unknown(&account);
    let args = case.args("worker", Some(&account));
    let question = case.press("agent.start", &args).await;
    let id = case.offered(&question, &account);

    let mut limit_only = consent(&args, &account, id.clone());
    limit_only[OFFER]
        .as_object_mut()
        .unwrap()
        .remove("confirm_extra_charge");
    let refused = case.press("agent.start", &limit_only).await;
    assert_eq!(
        refused["ok"], false,
        "a limit-only yes cannot authorize possible extra charges: {refused}"
    );
    let latest_offer = case.offered(&refused, &account);
    assert_ne!(latest_offer, id);

    let accepted = consent(&args, &account, latest_offer);
    let result = case.press("agent.start", &accepted).await;
    case.started(&result, &account);
}

/// Codex has no extra charges and its last quota sample names an empty credit balance.
fn no_charge_reading(case: &Case, account: &Account, at: i64) {
    account.reading_at(&case.core, 20, at + FIVE_HOURS, at);
    assert_eq!(
        case.core
            .db()
            .execute(
                r#"UPDATE account_readings SET reading = json_set(reading, '$.codex_credits',
                    json('{"balance":0,"unlimited":false}')) WHERE account_id = ?1"#,
                [&account.id],
            )
            .unwrap(),
        1
    );
}

async fn question_without_charges(all: bool) -> (Case, Account, Value) {
    let mut case = Case::new().await;
    let account = case.account("work").await;
    let target = json!({"account_id": account.id});
    ok(&case
        .owner
        .req("account.check_sign_in", target.clone())
        .await);
    ok(&case
        .owner
        .req(
            "account.update",
            json!({"account_id": account.id, "overage": "none"}),
        )
        .await);
    if all {
        // A previous number keeps this account out of the never-numbered exception.
        let observed = now() - FIVE_HOURS;
        account.reading_at(&case.core, 20, observed + FIVE_HOURS, observed);
    }
    // The person has disabled extra charges. Codex can report an empty credit
    // balance even when it has no quota windows to report.
    fs::write(
        account.home.join(CODEX_LIMIT_ANSWER),
        json!({"rateLimits": {
            "limitId": "codex",
            "credits": {"hasCredits": false, "balance": "0", "unlimited": false},
        }})
        .to_string(),
    )
    .unwrap();
    let answer = case.owner.req("account.read_limits", target).await;
    let reading = &ok(&answer)["reading"];
    assert_eq!(reading["verdict"], "unknown", "{answer}");
    assert_eq!(reading["codex_credits"]["balance"], 0, "{answer}");

    if all {
        all_accounts::works_on_all(&case.core, &case.project);
    } else {
        case.plan(&[(&account, None)]);
    }
    let args = case.args("worker", Some(&account));
    let question = case.press("agent.start", &args).await;
    let offer = &question["error"]["details"][OFFER];
    assert_eq!(question["ok"], false, "{question}");
    assert_eq!(question["error"]["details"]["account_id"], account.id);
    assert_eq!(offer["may_charge_extra"], false, "{question}");
    assert!(offer["offer_id"].is_string(), "{question}");
    let mut press = consent(&args, &account, offer["offer_id"].clone());
    press[OFFER]["confirm_extra_charge"] = json!(false);
    (case, account, press)
}

async fn enable_charges(case: &mut Case, account: &Account) {
    ok(&case
        .owner
        .req(
            "account.update",
            json!({"account_id": account.id, "overage": "possible"}),
        )
        .await);
}

fn stale_question_does_not_start(case: &Case, reply: &Value) {
    assert_eq!(
        reply["error"]["details"]["reason"], "unknown_limit_offer_changed",
        "changed charge terms must refuse the old unknown-limit yes: {reply}"
    );
    assert!(
        case.launches
            .recv_timeout(Duration::from_millis(100))
            .is_err(),
        "stale consent must leave the generation untouched"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changed_charge_terms_invalidate_the_unknown_offer_when_room_is_known() {
    let (mut case, account, press) = question_without_charges(false).await;
    enable_charges(&mut case, &account).await;
    no_charge_reading(&case, &account, now());

    let reply = case.press("agent.start", &press).await;
    stale_question_does_not_start(&case, &reply);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changed_charge_terms_invalidate_the_unknown_offer_on_all_accounts() {
    let (mut case, account, press) = question_without_charges(true).await;
    enable_charges(&mut case, &account).await;

    let reply = case.press("agent.start", &press).await;
    stale_question_does_not_start(&case, &reply);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unchanged_charge_terms_keep_the_unknown_offer_when_room_is_known() {
    let (mut case, account, press) = question_without_charges(false).await;
    no_charge_reading(&case, &account, now());

    let reply = case.press("agent.start", &press).await;
    case.started(&reply, &account);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_different_account_gets_its_own_unknown_limit_offer() {
    let mut case = Case::new().await;
    let first = case.account("first").await;
    let second = case.account("second").await;
    case.plan(&[(&first, None), (&second, None)]);
    case.unknown(&first);
    case.unknown(&second);

    let args = case.args("worker", Some(&first));
    let response = case.press("agent.start", &args).await;
    let old = case.offered(&response, &first);
    let args = consent(&case.args("worker", Some(&second)), &second, old.clone());
    let refused = case.press("agent.start", &args).await;
    assert_ne!(case.offered(&refused, &second), old);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_claude_resume_keeps_its_unknown_limit_consent() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account =
        Account::register(&core, &mut owner, "work", AccountClient::ClaudeCode, false).await;
    account.reading(&core, 20, now() + FIVE_HOURS);
    let (first, launch) = core
        .launch(&mut owner, &project, &account.id, "worker", "worker")
        .await;
    let _peer = verified_claude(&core, &first["terminal"], &launch, false).await;
    ok(&owner
        .mutation("agent.stop", stop(&first), Uuid::now_v7())
        .await);
    plan(&core, &project, &[(&account, None)], &[], false);
    let role = first["role"]["id"].as_str().unwrap();
    assert_eq!(
        core.service()
            .store_handle()
            .unwrap()
            .lock()
            .unwrap()
            .role_choice(role)
            .unwrap(),
        Some((AccountClient::ClaudeCode, account.id.clone())),
    );

    // The fixture performs the same gate check on platforms where Claude quota probing is disabled.
    crate::supervisor::duty::ASKABLE
        .lock()
        .unwrap()
        .push(account.id.clone());
    let at = now() - 60 * 60 * 1000;
    account.reading_at(&core, 20, at + FIVE_HOURS, at);
    let mut args = stop(&first);
    args["session"] = json!("resume");
    let question = owner
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    let details = &question["error"]["details"];
    assert_eq!(details["reason"], "vendor_limit_unknown", "{question}");
    assert_eq!(details["account_id"], account.id, "{question}");
    let offer = &details[OFFER];
    assert!(offer["offer_id"].is_string(), "{question}");
    assert_eq!(offer["may_charge_extra"], false, "{question}");
    assert_no_launch(&core);

    let mut args = consent(&args, &account, offer["offer_id"].clone());
    args[OFFER]["confirm_extra_charge"] = json!(false);
    let answer = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    crate::supervisor::duty::ASKABLE
        .lock()
        .unwrap()
        .retain(|id| id != &account.id);
    assert_account(ok(&answer), &account);
    assert_resume(&last_launch(&core), &account, &launch);
}
