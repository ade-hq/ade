//! What is stored says a token, no settings name one, and the client can say something else by now:
//! the person has signed in with their plan again, outside adehq. The refusal of a start is the
//! reason to ask the client once more (docs/contracts/accounts.md 3.4).
use super::*;
use crate::pick::after_choice;

/// An agent named `key` that the lead starts without naming an account.
async fn starts(lead: &mut Client, project: &str, key: &str) -> Value {
    let args = json!({"project_id": project, "client": "claude_code",
        "role": {"key": key, "title": key}, "cwd": {"kind": "project"},
        "control": {"set": "worker"}});
    lead.mutation("agent.start", args, Uuid::now_v7()).await
}

/// A lead on a stored token that no settings name, with room, and what its client says now.
async fn a_lead_on_a_stored_token(now_stands: Now) -> (Case, Client) {
    let (case, lead) = a_lead_on_its_own_account().await;
    case.since_the_reading(&case.own, now_stands);
    stands(&case.core, &case.own, TOKEN);
    (case, lead)
}

async fn asks_no_person(case: &mut Case) {
    let list = case.owner.req("control.approval.list", json!({})).await;
    assert_eq!(ok(&list)["approvals"], json!([]));
}

/// Event: a lead starts another agent without naming an account. The client is asked once. It names
/// the plan: the agent starts and no person is asked. It names a token or a key, or says nothing:
/// the start is refused as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_that_only_a_stored_token_refuses_asks_the_client_once() {
    for now_stands in [Now::Plan, Now::Token, Now::Key, Now::Silent] {
        let (mut case, mut lead) = a_lead_on_a_stored_token(now_stands).await;
        let before = asked_who(&case.own);
        let answer = starts(&mut lead, &case.project, "one").await;
        println!("{now_stands:?}: {answer}");
        let asked = asked_who(&case.own) - before;
        if now_stands == Now::Plan {
            assert_account(ok(&answer), &case.own);
            assert_home(&case.launched(), &case.own);
        } else {
            assert_eq!(answer["error"]["code"], "no_account", "{answer}");
            says_unverified(&answer, &case.own);
            case.nobody_launched();
        }
        assert_eq!(asked, 1, "{now_stands:?}: the questions of one start");
        asks_no_person(&mut case).await;
    }
}

/// Event: the same lead begins a new session of an agent that is there already. That asks the client
/// once too, and only the plan starts it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_session_that_only_a_stored_token_refuses_asks_the_client_once() {
    for now_stands in [Now::Plan, Now::Token] {
        let mut case = Case::new(AccountClient::ClaudeCode).await;
        let role = case.working().await;
        let (mut case, mut lead) = leads(case).await;
        case.since_the_reading(&case.own, now_stands);
        stands(&case.core, &case.own, TOKEN);
        let before = asked_who(&case.own);
        let answer = role.relaunch(&mut lead, 1, json!({})).await;
        println!("{now_stands:?}, a new session: {answer}");
        let asked = asked_who(&case.own) - before;
        if now_stands == Now::Plan {
            assert_account(ok(&answer), &case.own);
            assert_ne!(case.launched().session, role.launch.session);
        } else {
            assert!(answer["error"].is_object(), "{answer}");
            case.nobody_launched();
            assert!(terminal_generation(&case.core, role.terminal(), 1).is_some());
        }
        assert_eq!(asked, 1, "{now_stands:?}: the questions of one session");
        asks_no_person(&mut case).await;
    }
}

/// Event: the client has named the plan for one start, and the person signs in outside adehq with a
/// sign-in that is billed by use. The next start asks again: the answer was for the first alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_answer_for_one_start_serves_no_other() {
    let (mut case, mut lead) = a_lead_on_a_stored_token(Now::Plan).await;
    let answer = starts(&mut lead, &case.project, "one").await;
    assert_account(ok(&answer), &case.own);
    case.launched();

    *case.answer.lock().unwrap() = Some("oauth_token");
    stands(&case.core, &case.own, TOKEN);
    let before = asked_who(&case.own);
    let answer = starts(&mut lead, &case.project, "two").await;
    println!("the second start: {answer}");
    assert!(answer["error"].is_object(), "{answer}");
    case.nobody_launched();
    assert_eq!(asked_who(&case.own) - before, 1);
    asks_no_person(&mut case).await;
}

/// Event: both accounts of the plan stand so, and both have room. One start puts one question, to
/// the first of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_start_puts_one_question_where_two_accounts_stand_so() {
    for now_stands in [Now::Plan, Now::Token] {
        let (mut case, mut lead) = a_lead_on_a_stored_token(now_stands).await;
        case.other.reading(&case.core, 20, now() + HOUR);
        stands(&case.core, &case.other, TOKEN);
        let asked = || asked_who(&case.own) + asked_who(&case.other);
        let before = asked();
        let answer = starts(&mut lead, &case.project, "one").await;
        println!("{now_stands:?}: {answer}");
        assert_eq!(asked() - before, 1, "{now_stands:?}");
        if now_stands == Now::Plan {
            assert!(answer["ok"] == true, "{answer}");
            case.launched();
        } else {
            assert_eq!(answer["error"]["code"], "no_account", "{answer}");
            case.nobody_launched();
        }
        asks_no_person(&mut case).await;
    }
}

/// Events: the account is used up, or nobody has said yet whether it charges extra. That refuses the
/// start whoever is signed in, so nobody is asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn where_more_than_the_token_refuses_nobody_is_asked() {
    for full in [true, false] {
        let (case, mut lead) = a_lead_on_a_stored_token(Now::Plan).await;
        if full {
            case.own.reading(&case.core, 100, now() + HOUR);
        } else {
            stands(&case.core, &case.own, (TOKEN.0, "unknown", TOKEN.2));
        }
        let before = asked_who(&case.own);
        let answer = starts(&mut lead, &case.project, "one").await;
        println!("used up {full}: {answer}");
        assert!(answer["error"].is_object(), "{answer}");
        case.nobody_launched();
        assert_eq!(asked_who(&case.own) - before, 0, "used up {full}");
    }
}

/// Event: the same account has no numbers, since adehq reads none while a token is stored. The
/// question brings them, so they do not stand in its way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn numbers_that_nobody_has_read_do_not_keep_the_question_back() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        // Nobody asks for the numbers there.
        return;
    }
    let (mut case, mut lead) = a_lead_on_a_stored_token(Now::Plan).await;
    case.without_numbers(TOKEN, Some("claude.ai")).await;
    let before = asked_who(&case.own);
    let answer = starts(&mut lead, &case.project, "one").await;
    println!("no numbers: {answer}");
    assert_account(ok(&answer), &case.own);
    assert_home(&case.launched(), &case.own);
    assert_eq!(asked_who(&case.own) - before, 1);
    asks_no_person(&mut case).await;
}

/// Event: the client names the plan, and before the agent is launched the person signs in there
/// again, outside adehq. Nobody knows of that sign-in who pays, so nothing starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_in_after_the_answer_stops_the_start_that_it_was_given_for() {
    if ade_platform::host_os() == ade_platform::HostOs::Macos {
        // The sign-in is in the keychain there, where adehq does not look.
        return;
    }
    let (mut case, mut lead) = a_lead_on_a_stored_token(Now::Plan).await;
    let file = case.own.home.join(".credentials.json");
    after_choice::set(&case.project, move |_| {
        fs::write(file, r#"{"another": "sign-in"}"#).unwrap();
    });
    let answer = starts(&mut lead, &case.project, "one").await;
    println!("another sign-in since: {answer}");
    let reason = &answer["error"]["details"]["reason"];
    assert_eq!(reason, "billing_unverified", "{answer}");
    assert_eq!(answer["error"]["details"]["account_id"], case.own.id);
    case.nobody_launched();
    asks_no_person(&mut case).await;
}

/// Event: the clients of two other accounts hang, and the whole time of the start is over with them.
/// The account with the stored token is not asked any more, so that the lead has its answer before
/// its own call ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_whose_time_is_over_puts_no_further_question() {
    // Two seconds for each question, and three and a third for the whole start.
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "vendor_command_timeout_ms = 2000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let claude = AccountClient::ClaudeCode;
    let third = Account::register(&core, &mut owner, "third", claude, false).await;
    let accounts = [&pair.first, &pair.second, &third];
    let all = accounts.map(|account| (account, None));
    plan(&core, &pair.project, &all, &[], false);
    let (_, launch) = core
        .launch(&mut owner, &pair.project, &pair.first.id, "lead", "lead")
        .await;
    let mut lead = core.capability(&launch).await.0;
    for account in accounts {
        account.reading_at(&core, 20, now() + HOUR, now() - MINUTE);
        fs::write(account.home.join("remote-settings.json"), "{}").unwrap();
    }
    let hang = [&pair.first, &pair.second];
    for account in hang {
        fs::write(account.home.join("auth-method"), "open").unwrap();
    }
    // The fixture counts the questions only where a method is named.
    fs::write(third.home.join("auth-method"), "claude.ai").unwrap();
    stands(&core, &third, TOKEN);
    core.service().accounts.proofs.age(MINUTE);
    let asked = |account: &Account| {
        fs::read(account.home.join("asked")).map_or(0, |questions| questions.len())
    };
    let before = accounts.map(asked);
    let answer = starts(&mut lead, &pair.project, "one").await;
    let after = accounts.map(asked);
    println!("asked {before:?}, then {after:?}: {answer}");
    assert_eq!(after[2], before[2], "the account with the stored token");
    let reason = &answer["error"]["details"]["reason"];
    assert_eq!(reason, "sign_in_unanswered", "{answer}");
    assert_no_launch(&core);
    // The clients leave, or the stop of the core would wait for them.
    for account in hang {
        fs::write(account.home.join("auth-method"), "claude.ai").unwrap();
    }
}
