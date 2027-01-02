//! A key that a client names is remembered, and that of Claude Code is not stored
//! (docs/contracts/accounts.md 4.4).
use super::*;
use crate::{accounts::moves::TargetRequest, wire::common::ErrorCode};

const BY_PLAN: Stands = ("subscription", "none", Some("claude.ai"));

impl Case {
    /// adehq asks the client of the account who is signed in, and the key that it names is stored
    /// nowhere.
    async fn hears(&self, account: &Account, now_stands: Now) {
        self.since_the_reading(account, now_stands);
        let key = self
            .asks_of(account, |service, row, cwd, billing| {
                service.time_route(row, cwd, billing).is_err()
            })
            .await;
        assert_eq!(key, now_stands == Now::Key);
        assert_said(&self.core, account, BY_PLAN);
    }

    async fn listed(&mut self) -> Value {
        let listed = self.owner.req("account.list", json!({})).await;
        let accounts = ok(&listed)["accounts"].as_array().unwrap();
        let own = accounts.iter().find(|one| one["id"] == json!(self.own.id));
        own.unwrap()["sign_in"].clone()
    }
}

/// Event: a person has signed the account in with a key outside adehq, and a start has asked its
/// client. The windows show the key at once, and the plan as soon as the client names it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_account_shows_a_remembered_key_until_the_client_names_the_plan() {
    let mut case = Case::new(AccountClient::ClaudeCode).await;
    let mut window = case.core.owner().await;
    let topics = json!({"topics": ["accounts"]});
    ok(&window.req("events.subscribe", topics).await);
    for (now_stands, shown) in [(Now::Key, "api_key"), (Now::Plan, "claude.ai")] {
        case.hears(&case.own, now_stands).await;
        let told = async {
            loop {
                let event = window.read().await;
                let account = &event["data"]["account"];
                if event["name"] == "account.updated"
                    && account["id"] == json!(case.own.id)
                    && account["sign_in"]["method"] == shown
                {
                    return;
                }
            }
        };
        let told = tokio::time::timeout(BOUND, told).await;
        assert!(told.is_ok(), "no window heard of {shown}");
        let listed = case.listed().await;
        println!("{now_stands:?}: {listed}");
        assert_eq!(listed["method"], shown);
        assert_eq!(listed["state"], "signed_in");
    }

    // Nobody is signed in any more: no remembered key makes the account look usable.
    case.hears(&case.own, Now::Key).await;
    {
        let handle = store(&case.core);
        let _held = handle.lock().unwrap();
        let out = "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_out')
                   WHERE id = ?1";
        assert_eq!(case.core.db().execute(out, [&case.own.id]).unwrap(), 1);
    }
    assert_eq!(case.listed().await["state"], "signed_out");
}

/// Event: the same, and a person opens the form for the agent there and presses. The form and the
/// press go by the plan's next account, as with a key that is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_plan_counts_a_remembered_key_before_a_press_and_at_it() {
    for now_stands in [Now::Plan, Now::Key] {
        let mut case = Case::new(AccountClient::ClaudeCode).await;
        let role = case.working().await;
        let both = [(&case.own, None), (&case.other, None)];
        plan(&case.core, &case.project, &both, &[], false);
        fs::write(case.other.home.join(CLAUDE_SIGNED_IN_WITH), "claude.ai").unwrap();
        let organization = Uuid::now_v7();
        claude_copy_organizations(&role.launch, &case.other, organization, organization);
        case.hears(&case.own, now_stands).await;
        let shown = role.preview(&case.core, &case.project, "resume").await;
        println!("{now_stands:?}: {shown}");
        let mut presser = case.core.owner().await;
        let args = role.args(1, json!({"session": "resume"}));
        let pressed = tokio::spawn(async move {
            presser
                .mutation("agent.relaunch", args, Uuid::now_v7())
                .await
        });
        let launch = case.launched();
        // A press that takes the session to another account is answered once it is proven there.
        let _proof = case.proves(&role, &launch).await;
        let answer = pressed.await.unwrap();
        println!("the press: {answer}");
        let goes_to = match now_stands {
            Now::Key => &case.other,
            _ => &case.own,
        };
        assert_eq!(shown["next"]["account_id"], json!(goes_to.id), "{shown}");
        assert_account(ok(&answer), goes_to);
    }
}

/// Event: the client of another account has named a key, and a person looks at the move of an agent
/// there, or a move has stopped its agent and is about to start it there. Nobody asks the client
/// then, and the remembered key refuses both.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_remembered_key_refuses_a_target_that_nobody_asks() {
    for now_stands in [Now::Plan, Now::Key] {
        let mut case = Case::new(AccountClient::ClaudeCode).await;
        let role = case.working().await;
        let both = [(&case.own, None), (&case.other, None)];
        plan(&case.core, &case.project, &both, &[], false);
        case.hears(&case.other, now_stands).await;
        let by_key = now_stands == Now::Key;

        let args = json!({"role_id": role.started["role"]["id"],
            "target": {"account_id": case.other.id, "session": "resume"}});
        let shown = case.owner.req("agent.handover_pack", args).await;
        println!("{now_stands:?}: {shown}");
        let reasons = ok(&shown)["resume"]["reasons"].as_array().unwrap().clone();
        assert_eq!(reasons.contains(&json!("metered")), by_key, "{shown}");

        let (service, cwd) = (case.core.service(), case.core.root.path().join("team"));
        let ids = [&case.own.id, &case.other.id].map(Clone::clone);
        let key = role.started["role"]["id"].as_str().unwrap().to_owned();
        let project = case.project.clone();
        let refusal = tokio::task::spawn_blocking(move || {
            let [source, target] = &ids;
            let request = TargetRequest {
                role_key: &key,
                source,
                target,
                client: AccountClient::ClaudeCode,
                cwd: &cwd,
                project: Some(&project),
                confirm_spend: false,
                billing: None,
                permission: crate::wire::agents::RolePermission::default(),
                by_hand: false,
                by_agent: false,
            };
            service.recheck_move_target(&request).err()
        });
        let refusal = refusal.await.unwrap();
        let code = refusal.map(|refusal| refusal.code);
        assert_eq!(code, by_key.then_some(ErrorCode::MeteredTarget));
    }
}

/// Event: the client has named a key, numbers of less than a minute ago are stored, and adehq is
/// restarted while an agent runs. The restart has forgotten the key, so nothing goes on by those
/// numbers: the client is asked first, and what it names now decides.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_agent_comes_back_by_numbers_from_before_the_restart() {
    for (answer, by_key) in [("unread claude.ai", false), ("unread api_key", true)] {
        let mut case = Case::new(AccountClient::ClaudeCode).await;
        let role = case.working().await;
        reboot_policy(&mut case.owner, &role.started).await;
        plan(&case.core, &case.project, &[(&case.own, None)], &[], false);
        case.hears(&case.own, Now::Key).await;
        *case.answer.lock().unwrap() = Some(answer);
        case.own.reading(&case.core, 20, now() + HOUR);
        let before = asked_who(&case.own);
        let Working {
            started,
            launch,
            peer,
        } = role;
        drop(peer);
        case.core.restart();
        let mut owner = case.core.owner().await;
        if by_key {
            let last = wait_recovery(&mut owner, &case.project, &started, "failed").await;
            assert_eq!(last["reason"], "billing_route", "{last}");
            case.nobody_launched();
        } else {
            assert_eq!(case.launched().session, launch.session);
        }
        let asked = asked_who(&case.own) - before;
        println!("{answer}: asked {asked}");
        assert!(asked > 0, "{answer}: nobody asked the client");
        assert_said(&case.core, &case.own, BY_PLAN);
    }
}

/// The clients say nothing of their limits after a restart. That of the other account says who is
/// signed in, by the plan or with a key.
const AFTER_A_RESTART: [(&str, bool); 2] = [("unread claude.ai", false), ("unread api_key", true)];

/// Event: adehq was restarted right after the numbers of another account were read, and a person
/// moves an agent there. The client is asked who pays, so those numbers still serve: no silence on
/// the limits refuses the press, and a key does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_after_a_restart_goes_by_the_numbers_from_before_it() {
    for (answer, by_key) in AFTER_A_RESTART {
        let mut case = Case::new(AccountClient::ClaudeCode).await;
        let role = case.working().await;
        let both = [(&case.own, None), (&case.other, None)];
        plan(&case.core, &case.project, &both, &[], false);
        let terminal = role.terminal()["id"].clone();
        let press = role.args(1, json!({"session": "resume", "account_id": case.other.id}));
        let Working { launch, peer, .. } = role;
        *case.answer.lock().unwrap() = Some(answer);
        case.other.reading(&case.core, 20, now() + HOUR);
        let before = asked_who(&case.other);
        drop(peer);
        case.core.restart();
        let mut person = case.core.owner().await;
        let pressed = tokio::spawn(async move {
            person
                .mutation("agent.relaunch", press, Uuid::now_v7())
                .await
        });
        if by_key {
            let refused = pressed.await.unwrap();
            assert_eq!(refused["error"]["code"], "metered_target", "{refused}");
            case.nobody_launched();
        } else {
            let Ok(next) = case.core.launches.recv_timeout(BOUND) else {
                panic!("{answer}: nothing was started: {:?}", pressed.await);
            };
            assert_resume(&next, &case.other, &launch);
            let current = json!({"id": terminal, "generation": 2});
            let _proof = verified_claude(&case.core, &current, &next, true).await;
            assert_account(ok(&pressed.await.unwrap()), &case.other);
        }
        let asked = asked_who(&case.other) - before;
        assert!(asked > 0, "{answer}: nobody asked the client who pays");
        assert_said(&case.core, &case.other, BY_PLAN);
    }
}

/// Event: the same restart while the agent's own account is used up, and the plan moves its agents
/// by itself. The recovery takes the agent to the other account by those numbers, and to no key.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_on_another_account_goes_by_the_numbers_from_before_the_restart() {
    for (answer, by_key) in AFTER_A_RESTART {
        let mut case = Case::new(AccountClient::ClaudeCode).await;
        let role = case.working().await;
        reboot_policy(&mut case.owner, &role.started).await;
        let both = [(&case.own, None), (&case.other, None)];
        plan(&case.core, &case.project, &both, &[], true);
        let Working {
            started,
            launch,
            peer,
        } = role;
        *case.answer.lock().unwrap() = Some(answer);
        case.own.reading(&case.core, 100, now() + HOUR);
        case.other.reading(&case.core, 20, now() + HOUR);
        let before = asked_who(&case.other);
        approve_claude_copy(&case.core, &case.project, &[&case.other]);
        drop(peer);
        case.core.restart();
        let asked = || asked_who(&case.other) > before;
        if by_key {
            wait("the question who pays", || asked().then_some(())).await;
            // Time for the start that would follow the answer.
            tokio::time::sleep(Duration::from_secs(2)).await;
            case.nobody_launched();
        } else {
            let Ok(next) = case.core.launches.recv_timeout(BOUND) else {
                let mut owner = case.core.owner().await;
                let listed = owner
                    .req("role.list", json!({"project_id": case.project}))
                    .await;
                let roles = ok(&listed)["roles"].as_array().unwrap();
                let role = roles
                    .iter()
                    .find(|role| role["id"] == started["role"]["id"]);
                panic!(
                    "{answer}: nothing was started: {}",
                    role.unwrap()["recovery"]
                );
            };
            assert_resume(&next, &case.other, &launch);
            assert!(asked(), "{answer}: nobody asked the client who pays");
        }
        assert_said(&case.core, &case.other, BY_PLAN);
    }
}

/// Event: an agent of Codex comes to the limit of its account, and the client of the plan's other one
/// names a key by now. The person reads once which account it is and which client, and the list of
/// the accounts shows the key, which nobody has stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_that_codex_named_is_told_by_the_name_of_the_account() {
    let mut case = Case::new(AccountClient::Codex).await;
    let service = case.core.service();
    let state = service.platform.paths.dirs().state.clone();
    fs::write(state.join("ui-settings.json"), r#"{"language":"en"}"#).unwrap();
    service.notifications.test_capture(&service);
    let role = case.working().await;
    let both = [(&case.own, None), (&case.other, None)];
    plan(&case.core, &case.project, &both, &[], true);
    case.since_the_reading(&case.other, Now::Key);
    case.own.reading(&case.core, 100, now() + HOUR);
    check_gates(&case.core, &case.project);
    let words = "The agent did not move to the account “other”: Codex runs on an API key there";
    let letters = || {
        let shown = service.notifications.test_shown();
        shown.iter().filter(|text| text.contains(words)).count()
    };
    wait("the letter about the key", || (letters() > 0).then_some(())).await;
    // Time for a second one, and for the start that would follow the stop.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(letters(), 1);
    case.nobody_launched();
    assert!(terminal_generation(&case.core, role.terminal(), 2).is_none());
    let listed = case.owner.req("account.list", json!({})).await;
    let accounts = ok(&listed)["accounts"].as_array().unwrap();
    let other = accounts
        .iter()
        .find(|one| one["id"] == json!(case.other.id));
    assert_eq!(other.unwrap()["sign_in"]["method"], "apiKey");
    let by_plan = ("subscription", "none", Some("chatgpt"));
    assert_said(&case.core, &case.other, by_plan);
}
