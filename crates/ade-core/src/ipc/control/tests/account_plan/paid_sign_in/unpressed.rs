//! Starts that nobody pressed: the client is asked right before each of them who pays (accounts.md
//! 5.3). The stored reading shows room and is a minute old, and the person has signed the account in
//! with a key outside adehq since. Only the client knows it.
use super::{all_accounts::works_on_all, failed_answers::agy, *};
use payer_files::Names;

mod agents_relaunch;
mod asked_again;
mod by_task;
mod downloads;
mod newer_answer;
mod one_after_another;
mod remembered;
mod unasked;
mod unnamed_token;

const MINUTE: i64 = 60_000;

/// What stands against a start by the plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Now {
    Plan,
    /// The client names a key.
    Key,
    /// The project's own settings carry one, of which the client says nothing.
    ProjectKey,
    /// The client names the token of a subscription.
    Token,
    /// The client gives no answer.
    Silent,
}

fn events(client: AccountClient) -> &'static [Now] {
    match client {
        AccountClient::ClaudeCode => &[Now::Key, Now::ProjectKey, Now::Silent, Now::Plan],
        _ => &[Now::Key, Now::Silent, Now::Plan],
    }
}

impl Case {
    /// The reading of a minute ago, and what holds since.
    fn since_the_reading(&self, account: &Account, now_stands: Now) {
        let (by_plan, keys) = methods(account.client);
        self.core.service().accounts.proofs.age(MINUTE);
        account.reading_at(&self.core, 20, now() + HOUR, now() - MINUTE);
        *self.answer.lock().unwrap() = match now_stands {
            Now::Silent if account.client == AccountClient::Codex => None,
            Now::Silent => Some("silent"),
            Now::Key => Some(keys[0]),
            Now::Token => Some("oauth_token"),
            Now::Plan | Now::ProjectKey => Some(by_plan),
        };
        if now_stands == Now::Key && account.client == AccountClient::Codex {
            fs::write(account.home.join(SIGNED_IN_WITH), keys[0]).unwrap();
        }
        if now_stands == Now::ProjectKey {
            let folder = self.core.root.path().join("team/.claude");
            fs::create_dir_all(&folder).unwrap();
            let settings = json!({"env": {"ANTHROPIC_API_KEY": "fixture"}});
            fs::write(folder.join("settings.json"), settings.to_string()).unwrap();
        }
        let stored = ("subscription", "none", Some(by_plan));
        assert_said(&self.core, account, stored);
    }

    /// The start was refused, and the client that is silent is named as the reason.
    #[track_caller]
    fn refused(&self, answer: &Value, now_stands: Now) {
        assert!(answer["error"].is_object(), "{now_stands:?}: {answer}");
        if now_stands == Now::Silent && self.own.client == AccountClient::ClaudeCode {
            let reason = &answer["error"]["details"]["reason"];
            assert_eq!(reason, "sign_in_unanswered", "{answer}");
        }
        self.nobody_launched();
    }

    /// The question that the recovery puts once an announced reset has passed.
    async fn asks_by_the_time(&self) -> std::result::Result<(), (bool, &'static str)> {
        use crate::{
            accounts::moves::RouteFailure, supervisor::recovery_reason::RecoveryEndReason,
        };
        let told = self
            .asks(|service, row, cwd, billing| service.time_route(row, cwd, billing))
            .await;
        told.map_err(|cause| match cause {
            RouteFailure::Wait(reason) => (true, reason),
            RouteFailure::GiveUp(RecoveryEndReason::BillingRoute) => (false, "billing_route"),
            RouteFailure::GiveUp(_) => (false, "another"),
        })
    }

    /// The question before every start that nobody pressed.
    async fn asks_who_pays(&self) -> std::result::Result<(), String> {
        self.asks(|service, row, cwd, billing| {
            (service.check_payer(row, cwd, billing))
                .map_err(|cause| Value::Object(cause.details).to_string())
        })
        .await
    }

    async fn asks<T: Send + 'static>(
        &self,
        question: impl FnOnce(
            &crate::supervisor::Service,
            &crate::store::AccountRecord,
            &Path,
            crate::accounts::moves::BillingCheck<'_>,
        ) -> T
        + Send
        + 'static,
    ) -> T {
        self.asks_of(&self.own, question).await
    }

    async fn asks_of<T: Send + 'static>(
        &self,
        account: &Account,
        question: impl FnOnce(
            &crate::supervisor::Service,
            &crate::store::AccountRecord,
            &Path,
            crate::accounts::moves::BillingCheck<'_>,
        ) -> T
        + Send
        + 'static,
    ) -> T {
        let row = {
            let handle = store(&self.core);
            let store = handle.lock().unwrap();
            store.account(&account.id).unwrap().unwrap()
        };
        let (service, cwd) = (self.core.service(), self.core.root.path().join("team"));
        tokio::task::spawn_blocking(move || {
            let env = service.platform.shells.base_environment(false).unwrap().env;
            let billing = crate::accounts::moves::BillingCheck {
                env: &env,
                codex_openai_thread: false,
            };
            question(&service, &row, &cwd, billing)
        })
        .await
        .unwrap()
    }

    /// Another agent, and one that works on the only account of the plan.
    async fn with_an_agent(client: AccountClient) -> (Self, Client, Working) {
        let mut case = Self::new(client).await;
        let lead = case.lead().await;
        let role = case.working().await;
        plan(&case.core, &case.project, &[(&case.own, None)], &[], false);
        (case, lead, role)
    }
}

/// Event: a lead sends its worker on in the session that it has.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reading_with_room_resumes_no_session_for_an_agent_where_a_key_pays_by_now() {
    for client in CLIENTS {
        for &now_stands in events(client) {
            let (case, mut lead, role) = Case::with_an_agent(client).await;
            case.since_the_reading(&case.own, now_stands);
            let press = json!({"session": "resume"});
            let answer = role.relaunch(&mut lead, 1, press).await;
            println!("{client:?}, {now_stands:?}: {answer}");
            if now_stands == Now::Plan {
                assert_account(ok(&answer), &case.own);
                assert_eq!(case.launched().session, role.launch.session);
            } else {
                case.refused(&answer, now_stands);
                assert!(terminal_generation(&case.core, role.terminal(), 1).is_some());
            }
        }
    }
}

/// The plan has nobody, and the account itself says that the subscription is not confirmed to pay,
/// for each model that was looked at.
fn says_unverified(answer: &Value, account: &Account) {
    let details = &answer["error"]["details"];
    assert_eq!(details["reason"], "no_eligible_option", "{answer}");
    let why: Vec<_> = (details["candidates"].as_array().unwrap().iter())
        .filter(|candidate| candidate["account_id"] == account.id)
        .map(|candidate| candidate["reasons"].as_array().unwrap())
        .collect();
    assert!(!why.is_empty(), "{answer}");
    let unverified = json!("billing_unverified");
    assert!(why.iter().all(|why| why.contains(&unverified)), "{answer}");
}

/// Event: the person has given the account the token of their subscription since. The agent's own
/// session goes on there where the settings name the token, and no agent is brought to such an
/// account: adehq cannot tell whose subscription the token is of (accounts.md 1.4).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_token_carries_the_agents_own_session_on_and_brings_no_agent_there() {
    let client = AccountClient::ClaudeCode;
    // The token stands in the account's settings, where a person puts it, or only the client tells.
    for in_settings in [true, false] {
        let (case, mut lead, role) = Case::with_an_agent(client).await;
        case.since_the_reading(&case.own, Now::Token);
        if in_settings {
            let settings = json!({"env": {"CLAUDE_CODE_OAUTH_TOKEN": "fixture"}});
            fs::write(case.own.home.join("settings.json"), settings.to_string()).unwrap();
        }
        let press = json!({"session": "resume"});
        let answer = role.relaunch(&mut lead, 1, press).await;
        println!("its own session, in the settings {in_settings}: {answer}");
        if !in_settings {
            // The client gives the same name to a sign-in that is billed by use.
            case.refused(&answer, Now::Token);
            says_unverified(&answer, &case.own);
            assert!(terminal_generation(&case.core, role.terminal(), 1).is_some());
            continue;
        }
        assert_account(ok(&answer), &case.own);
        assert_eq!(case.launched().session, role.launch.session);
    }

    // At the limit of its own account the plan has the other one, with room.
    let mut case = Case::new(client).await;
    let role = case.working().await;
    let both = [(&case.own, None), (&case.other, None)];
    plan(&case.core, &case.project, &both, &[], true);
    case.since_the_reading(&case.other, Now::Token);
    case.own.reading(&case.core, 100, now() + HOUR);
    check_gates(&case.core, &case.project);
    wait("the stop at the limit", || {
        let ended = "SELECT end_reason FROM generations WHERE terminal_id = ?1 AND n = 1";
        let terminal = [role.terminal()["id"].as_str()];
        (case.core.db())
            .query_row(ended, terminal, |row| row.get::<_, Option<String>>(0))
            .unwrap()
    })
    .await;
    // Time for the start that would follow the stop.
    tokio::time::sleep(Duration::from_secs(2)).await;
    case.nobody_launched();
    assert!(terminal_generation(&case.core, role.terminal(), 2).is_none());
}

/// Event: the same account, and a lead starts another agent there. The plan has no other account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_starts_no_other_agent_where_a_token_pays_by_now() {
    let client = AccountClient::ClaudeCode;
    for now_stands in [Now::Token, Now::Plan] {
        let (case, mut lead, _role) = Case::with_an_agent(client).await;
        case.since_the_reading(&case.own, now_stands);
        let args = json!({"project_id": case.project, "client": client,
            "role": {"key": "another", "title": "another"}, "cwd": {"kind": "project"},
            "control": {"set": "worker"}});
        let answer = lead.mutation("agent.start", args, Uuid::now_v7()).await;
        println!("{now_stands:?}, another agent: {answer}");
        if now_stands == Now::Plan {
            assert_account(ok(&answer), &case.own);
            assert_home(&case.launched(), &case.own);
            continue;
        }
        let started = &answer["result"]["terminal"];
        assert!(started.is_null(), "nobody was started there: {started}");
        case.refused(&answer, now_stands);
    }
}

/// A lead on the first of two accounts, in a project on all of them. The other one is used up.
async fn a_lead_on_its_own_account() -> (Case, Client) {
    leads(Case::new(AccountClient::ClaudeCode).await).await
}

async fn leads(mut case: Case) -> (Case, Client) {
    let (_, process) = (case.core)
        .launch(&mut case.owner, &case.project, &case.own.id, "pm", "pm")
        .await;
    let lead = case.core.capability(&process).await.0;
    works_on_all(&case.core, &case.project);
    case.other.reading(&case.core, 100, now() + HOUR);
    (case, lead)
}

/// The press of an agent that names no account.
async fn starts_another(lead: &mut Client, project: &str) -> Value {
    let args = json!({"project_id": project, "client": "claude_code",
        "role": {"key": "another", "title": "another"}, "cwd": {"kind": "project"},
        "control": {"set": "worker"}});
    lead.mutation("agent.start", args, Uuid::now_v7()).await
}

const TOKEN: Stands = ("subscription", "none", Some("oauth_token"));

/// Event: a person works on the token of their subscription, in a project on all accounts, and their
/// lead starts another agent. The agent goes where the lead already works, and only while the client
/// names the token at that moment.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_on_a_token_starts_another_agent_on_its_own_account_only() {
    // The core has heard of the token before, or only the settings and the client know of it.
    for (stored, numbered) in [(true, true), (true, false), (false, true)] {
        for now_stands in [Now::Token, Now::Key, Now::Silent] {
            let (case, mut lead) = a_lead_on_its_own_account().await;
            // Only there does the start wait for a client that gives no answer.
            if now_stands != Now::Key {
                Names::Token.written(&case.core, &case.own);
            }
            case.since_the_reading(&case.own, now_stands);
            let by_plan = ("subscription", "none", Some("claude.ai"));
            let row = if stored { TOKEN } else { by_plan };
            if numbered {
                stands(&case.core, &case.own, row);
            } else {
                let answer = *case.answer.lock().unwrap();
                case.without_numbers(row, answer).await;
            }
            let answer = starts_another(&mut lead, &case.project).await;
            println!("stored {stored}, a number {numbered}, {now_stands:?}: {answer}");
            if now_stands == Now::Token {
                assert_account(ok(&answer), &case.own);
                assert_home(&case.launched(), &case.own);
            } else {
                case.refused(&answer, now_stands);
            }
        }
    }
}

/// Event: the same lead, whose account is the first of the project's and has room. The other one is
/// signed in as the plan has it and has room too: the new agent goes there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_on_a_token_starts_another_agent_on_an_ordinary_account_with_room() {
    for stored in [true, false] {
        let (case, mut lead) = a_lead_on_its_own_account().await;
        case.since_the_reading(&case.own, Now::Token);
        if stored {
            stands(&case.core, &case.own, TOKEN);
        }
        fs::write(case.other.home.join(CLAUDE_SIGNED_IN_WITH), "claude.ai").unwrap();
        case.other.reading(&case.core, 20, now() + HOUR);
        let answer = starts_another(&mut lead, &case.project).await;
        println!("stored {stored}, room elsewhere: {answer}");
        assert_account(ok(&answer), &case.other);
        assert_home(&case.launched(), &case.other);
    }
}

/// Event: a lead works on the token of the person's subscription, in a project with a list of its
/// own on which that account stands, and starts another agent. An agent starts nobody on the token
/// there, whether only the client knows of it or the core has heard of it before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_on_a_token_starts_nobody_in_a_project_with_a_list_of_its_own() {
    let mut started = Vec::new();
    for (stored, numbered) in [(false, true), (true, true), (true, false)] {
        let mut case = Case::new(AccountClient::ClaudeCode).await;
        plan(&case.core, &case.project, &[(&case.own, None)], &[], false);
        let (_, process) = (case.core)
            .launch(&mut case.owner, &case.project, &case.own.id, "pm", "pm")
            .await;
        let mut lead = case.core.capability(&process).await.0;
        case.since_the_reading(&case.own, Now::Token);
        if !numbered {
            let answer = *case.answer.lock().unwrap();
            case.without_numbers(TOKEN, answer).await;
        } else if stored {
            stands(&case.core, &case.own, TOKEN);
        }
        let answer = starts_another(&mut lead, &case.project).await;
        println!("stored {stored}, a number {numbered}, a list of its own: {answer}");
        if answer["ok"] == true {
            started.push((stored, numbered));
            continue;
        }
        case.refused(&answer, Now::Token);

        if !stored {
            // It was the token alone that refused.
            *case.answer.lock().unwrap() = Some("claude.ai");
            let answer = starts_another(&mut lead, &case.project).await;
            assert_account(ok(&answer), &case.own);
            assert_home(&case.launched(), &case.own);
        }
    }
    assert!(
        started.is_empty(),
        "started on a token, by (stored, a number): {started:?}"
    );
}

/// Event: the same lead begins a new session of an agent that is there already. That is no start of
/// another agent, and the token refuses it as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_on_a_token_begins_no_new_session_of_an_agent_there() {
    let mut case = Case::new(AccountClient::ClaudeCode).await;
    let role = case.working().await;
    let (case, mut lead) = leads(case).await;
    case.since_the_reading(&case.own, Now::Token);
    let answer = role.relaunch(&mut lead, 1, json!({})).await;
    println!("a new session: {answer}");
    case.refused(&answer, Now::Token);
    assert!(terminal_generation(&case.core, role.terminal(), 1).is_some());
}

/// Event: the same lead, and the token is that of the other account, which has room. The lead's own
/// account is used up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_starts_nobody_on_the_token_of_another_account() {
    for stored in [true, false] {
        let (case, mut lead) = a_lead_on_its_own_account().await;
        case.since_the_reading(&case.other, Now::Token);
        if stored {
            stands(&case.core, &case.other, TOKEN);
        }
        case.own.reading(&case.core, 100, now() + HOUR);
        let answer = starts_another(&mut lead, &case.project).await;
        println!("stored {stored}: {answer}");
        case.refused(&answer, Now::Token);
    }
}

/// Event: the same lead, and extra charges are possible on its account, or nobody has said yet
/// whether they are. Its press starts nobody, and the person is not asked to open the token to it. Of
/// the other account, used up and open too, the lead hears when it has room again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_on_a_token_starts_nobody_where_extra_charges_are_not_ruled_out() {
    let mut came = Vec::new();
    for (overage, of_the_other) in [
        ("possible", "none"),
        ("unknown", "none"),
        ("unknown", "unknown"),
    ] {
        let (case, mut lead) = a_lead_on_its_own_account().await;
        Names::Token.written(&case.core, &case.own);
        case.since_the_reading(&case.own, Now::Token);
        let other = ("subscription", of_the_other, Some("claude.ai"));
        stands(&case.core, &case.other, other);
        stands(&case.core, &case.own, (TOKEN.0, overage, TOKEN.2));
        let answer = starts_another(&mut lead, &case.project).await;
        println!("{overage}, the other {of_the_other}: {answer}");
        let started = case.core.launches.try_recv().is_ok();
        let code = answer["error"]["code"].as_str().unwrap_or("started");
        came.push((overage, of_the_other, code.to_owned(), started));

        // It was the word on extra charges alone that refused.
        stands(&case.core, &case.own, TOKEN);
        let answer = starts_another(&mut lead, &case.project).await;
        println!("{overage}, then none: {answer}");
        if !started {
            assert_account(ok(&answer), &case.own);
            assert_home(&case.launched(), &case.own);
        }
    }
    // Every row is told, so that none hides another.
    let expected = [
        ("possible", "none", "no_account".to_owned(), false),
        ("unknown", "none", "no_account".to_owned(), false),
        ("unknown", "unknown", "account_unusable".to_owned(), false),
    ];
    assert_eq!(came, expected, "the lead's account, the other, the answer");
}

/// Event: the same lead, whose token brings no extra charges, and the other account has room, but
/// nobody has said whether it can charge. The new agent goes where the lead works, and no person is
/// asked about the other one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_on_a_token_starts_on_it_beside_an_account_nobody_answered_for() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        // Nobody is asked there.
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    let (case, mut lead) = a_lead_on_its_own_account().await;
    Names::Token.written(&case.core, &case.own);
    case.since_the_reading(&case.own, Now::Token);
    stands(&case.core, &case.own, TOKEN);
    case.other.reading(&case.core, 20, now() + HOUR);
    let open = ("subscription", "unknown", Some("claude.ai"));
    stands(&case.core, &case.other, open);
    let answer = starts_another(&mut lead, &case.project).await;
    println!("an open account with room: {answer}");
    assert_eq!(answer["ok"], true, "the lead's own account: {answer}");
    assert_account(ok(&answer), &case.own);
    assert_home(&case.launched(), &case.own);
}

/// Event: the same lead in a folder with an organisation's settings, and any folder on Windows. Nobody
/// asks for the limits there, so the client is only asked who pays. The lead starts another agent
/// where the client names the token now, and nobody where it names a key, whatever is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_on_a_token_is_asked_who_pays_where_nobody_asks_for_the_limits() {
    let (own, project) = ("own", "project");
    let token = json!({"env": {"CLAUDE_CODE_OAUTH_TOKEN": "fixture"}});
    let key = json!({"env": {"ANTHROPIC_API_KEY": "fixture"}});
    let command = json!({"apiKeyHelper": "print-a-key"});
    let address = json!({"env": {"ANTHROPIC_BASE_URL": "https://fixture.invalid"}});
    let provider = json!({"env": {"CLAUDE_CODE_USE_BEDROCK": "1"}});
    let mut came = Vec::new();
    let mut expected = Vec::new();
    for (what, settings, starts) in [
        ("a stored token", None, false),
        ("a token that the client names", Some((own, &token)), true),
        ("a key", Some((own, &key)), false),
        ("a key of the project", Some((project, &key)), false),
        ("a command", Some((own, &command)), false),
        ("another address", Some((own, &address)), false),
        ("another way of paying", Some((own, &provider)), false),
        ("a key that was named", None, false),
    ] {
        let (case, mut lead) = a_lead_on_its_own_account().await;
        fs::write(case.own.home.join("remote-settings.json"), "{}").unwrap();
        let names_it = what == "a token that the client names";
        case.since_the_reading(&case.own, if names_it { Now::Token } else { Now::Key });
        stands(&case.core, &case.own, TOKEN);
        if let Some((whose, settings)) = settings {
            let folder = if whose == own {
                case.own.home.clone()
            } else {
                case.core.root.path().join("team/.claude")
            };
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("settings.json"), settings.to_string()).unwrap();
        }
        if what == "a key that was named" {
            assert_eq!(case.asks_by_the_time().await, Err((false, "billing_route")));
        }
        assert_said(&case.core, &case.own, TOKEN);
        let answer = starts_another(&mut lead, &case.project).await;
        println!("asked who pays, {what}: {answer}");
        let started = answer["ok"] == true;
        if started {
            assert_account(ok(&answer), &case.own);
            assert_home(&case.launched(), &case.own);
        }
        case.nobody_launched();
        came.push((what, started));
        expected.push((what, starts));
    }
    // Every row is told, so that none hides another.
    assert_eq!(
        came, expected,
        "what stands there, whether the lead started"
    );
}

/// Event: the same lead on the token of a plan that Claude Code gives no limits for, and its session
/// has told numbers since. Its client has run there, so it is asked right before the start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_on_a_token_whose_numbers_a_session_told_is_asked_who_pays() {
    let mut came = Vec::new();
    for now_stands in [Now::Token, Now::Key, Now::Silent] {
        let (case, mut lead) = a_lead_on_its_own_account().await;
        // The client is asked only where the settings name the token.
        if now_stands != Now::Key {
            Names::Token.written(&case.core, &case.own);
        }
        case.since_the_reading(&case.own, now_stands);
        on_a_plan_without_numbers(&case.core, &case.own, true);
        stands(&case.core, &case.own, TOKEN);
        let answer = starts_another(&mut lead, &case.project).await;
        println!("told by a session, {now_stands:?}: {answer}");
        let started = answer["ok"] == true;
        if started {
            assert_home(&case.launched(), &case.own);
        } else {
            case.refused(&answer, now_stands);
        }
        came.push((now_stands, started));
    }
    // Every row is told, so that none hides another.
    let expected = [(Now::Token, true), (Now::Key, false), (Now::Silent, false)];
    assert_eq!(came, expected);
}

/// Event: an agent comes to the limit of its account, or the computer restarts while that account is
/// used up, in a project on all accounts. The other account has room and a token. Nobody pressed, so
/// nobody is brought there, while the plan's own sign-in takes the agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_move_and_no_recovery_brings_an_agent_of_all_accounts_to_a_token() {
    for (restarts, method) in [
        (false, "claude.ai"),
        (false, "oauth_token"),
        (true, "claude.ai"),
        (true, "oauth_token"),
    ] {
        let mut case = Case::new(AccountClient::ClaudeCode).await;
        let role = case.working().await;
        reboot_policy(&mut case.owner, &role.started).await;
        works_on_all(&case.core, &case.project);
        fs::write(case.other.home.join(CLAUDE_SIGNED_IN_WITH), method).unwrap();
        let row = ("subscription", "none", Some(method));
        stands(&case.core, &case.other, row);
        let terminal = role.terminal().clone();
        let Working {
            started,
            launch,
            peer,
        } = role;
        approve_claude_copy(&case.core, &case.project, &[&case.other]);
        case.own.reading(&case.core, 100, now() + HOUR);
        if restarts {
            drop(peer);
            case.core.restart();
        } else {
            check_gates(&case.core, &case.project);
        }
        println!("after a restart {restarts}, the other account by {method}");
        if method == "claude.ai" {
            assert_resume(&case.launched(), &case.other, &launch);
            continue;
        }
        if restarts {
            let mut owner = case.core.owner().await;
            let until = Instant::now() + BOUND;
            loop {
                let args = json!({"project_id": case.project});
                let listed = owner.req("role.list", args).await;
                let roles = ok(&listed)["roles"].as_array().unwrap();
                let role = (roles.iter())
                    .find(|role| role["id"] == started["role"]["id"])
                    .unwrap();
                if !role["recovery"]["waiting"].is_null() {
                    println!("the recovery waits: {}", role["recovery"]["waiting"]);
                    break;
                }
                assert!(Instant::now() < until, "waiting for the recovery: {role}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        } else {
            wait("the stop at the limit", || {
                let ended = "SELECT end_reason FROM generations WHERE terminal_id = ?1 AND n = 1";
                (case.core.db())
                    .query_row(ended, [terminal["id"].as_str()], |row| {
                        row.get::<_, Option<String>>(0)
                    })
                    .unwrap()
            })
            .await;
        }
        // Time for the start that would follow.
        tokio::time::sleep(Duration::from_secs(2)).await;
        case.nobody_launched();
        assert!(terminal_generation(&case.core, &terminal, 2).is_none());
        assert_said(&case.core, &case.other, row);
    }
}

/// Event: the same, and the account with room is one of Antigravity, of which the person said that
/// nothing extra can be charged. The program never shows who pays, so nobody is brought there. adehq
/// reads no list of its models yet, which would hold it too, so the reason is looked at.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_move_and_no_recovery_brings_an_agent_to_a_program_that_never_shows_who_pays() {
    let mut came = Vec::new();
    for road in ["a move", "a recovery"] {
        let mut case = Case::new(AccountClient::ClaudeCode).await;
        // The work could begin anew in another program here.
        pack_git(&case.core, true);
        let Working { started, peer, .. } = case.working().await;
        reboot_policy(&mut case.owner, &started).await;
        let (free, _, launches) = agy(&case.core, &mut case.owner).await;
        // The other account of Claude Code takes nobody without its name.
        let paid = ("subscription", "possible", Some("claude.ai"));
        stands(&case.core, &case.other, paid);
        works_on_all(&case.core, &case.project);
        case.own.reading(&case.core, 100, now() + HOUR);
        if road == "a recovery" {
            drop(peer);
            case.core.restart();
        } else {
            check_gates(&case.core, &case.project);
        }
        // The first choice was the one of the start.
        let choice = wait("the choice of another account", || {
            keep_model::decisions(&case.core, &started)
                .into_iter()
                .nth(1)
        })
        .await;
        println!("{road}: {choice}");
        let mut there = (choice["considered"].as_array().unwrap().iter())
            .filter(|row| row["account_id"] == json!(free.id))
            .peekable();
        let by_payer = there.peek().is_some()
            && there.all(|row| {
                let mut blockers = row["blockers"].as_array().unwrap().iter();
                blockers.any(|by| by["reason"] == "billing_unverified")
            });
        // Time for the start that would follow.
        tokio::time::sleep(Duration::from_secs(2)).await;
        let next = terminal_generation(&case.core, &started["terminal"], 2);
        let somebody = next.is_some() || launches.try_recv().is_ok();
        let result = choice["result"]["kind"].clone();
        came.push((road, result, by_payer, somebody));
        assert_no_launch(&case.core);
    }
    let left_out = |road| (road, json!("refused"), true, false);
    assert_eq!(
        came,
        [left_out("a move"), left_out("a recovery")],
        "the road, the choice, whether the payer keeps Antigravity out, whether anybody came"
    );
}

/// Event: an agent comes to the limit of its account, and its session cannot go to the other one,
/// so the plan would begin a new session there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_session_begins_after_a_stop_where_a_token_pays_by_now() {
    for now_stands in [Now::Token, Now::Plan] {
        let mut case = Case::new(AccountClient::ClaudeCode).await;
        pack_git(&case.core, true);
        let role = case.working().await;
        let both = [(&case.own, None), (&case.other, None)];
        plan(&case.core, &case.project, &both, &[], true);
        let folder = case.other.home.join("projects/team-fixture");
        fs::create_dir_all(&folder).unwrap();
        let history = folder.join(format!("{}.jsonl", role.launch.session));
        fs::write(history, b"another history\n").unwrap();
        case.since_the_reading(&case.other, now_stands);
        case.own.reading(&case.core, 100, now() + HOUR);
        check_gates(&case.core, &case.project);
        if now_stands == Now::Plan {
            let next = case.launched();
            assert_home(&next, &case.other);
            assert_ne!(next.session, role.launch.session);
            continue;
        }
        wait("the stop at the limit", || {
            let ended = "SELECT end_reason FROM generations WHERE terminal_id = ?1 AND n = 1";
            let terminal = [role.terminal()["id"].as_str()];
            (case.core.db())
                .query_row(ended, terminal, |row| row.get::<_, Option<String>>(0))
                .unwrap()
        })
        .await;
        // Time for the start that would follow the stop.
        tokio::time::sleep(Duration::from_secs(2)).await;
        let next = terminal_generation(&case.core, role.terminal(), 2);
        println!("{now_stands:?}, a new session began: {}", next.is_some());
        assert!(next.is_none(), "nobody was started there");
        case.nobody_launched();
    }
}

/// Event: an agent on Codex comes to the limit of its account. The client of the other one names a key,
/// or nobody knows of extra charges past its plan. Nobody goes there. The agent waits for neither, so
/// its tab has the limit of its own account with the reset, and the plan's list says which it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_agent_that_goes_nowhere_says_whether_a_key_or_extra_charges_are_in_the_way() {
    let mut came = Vec::new();
    for by_key in [true, false] {
        let mut case = Case::new(AccountClient::Codex).await;
        let role = case.working().await;
        let both = [(&case.own, None), (&case.other, None)];
        plan(&case.core, &case.project, &both, &[], true);
        if by_key {
            case.since_the_reading(&case.other, Now::Key);
        } else {
            let row = ("subscription", "unknown", Some("chatgpt"));
            stands(&case.core, &case.other, row);
        }
        let reset = now() + HOUR;
        case.own.reading(&case.core, 100, reset);
        check_gates(&case.core, &case.project);
        wait("the stop at the limit", || {
            let ended = "SELECT end_reason FROM generations WHERE terminal_id = ?1 AND n = 1";
            let terminal = [role.terminal()["id"].as_str()];
            (case.core.db())
                .query_row(ended, terminal, |row| row.get::<_, Option<String>>(0))
                .unwrap()
        })
        .await;
        // Time for the start that would follow the stop.
        tokio::time::sleep(Duration::from_secs(2)).await;
        case.nobody_launched();
        let project = json!({"project_id": case.project});
        let tabs = ok(&case.owner.req("terminal.list", project).await)["terminals"].clone();
        let tabs = tabs.as_array().unwrap();
        let tab = tabs.iter().find(|tab| tab["id"] == role.terminal()["id"]);
        let tab = tab.unwrap();
        let mut picker = directory_test_picker(&case.core).await;
        let args = json!({"project_id": case.project, "target": "new_agent",
            "client": case.own.client});
        let shown = ok(&picker.req("account.plan.preview", args).await).clone();
        println!("a key {by_key}: {tab}, the plan: {shown}");
        assert!(tab["account_move_blocked"].is_null(), "{tab}");
        let stop = &tab["agent"]["gate_stop"];
        assert_eq!(stop["gate"], "vendor_limit", "{tab}");
        assert_eq!(stop["resets_at"], timestamp(reset), "{tab}");
        let other = json!(case.other.id);
        let skipped = shown["skipped"].as_array().unwrap();
        let other = skipped.iter().find(|skip| skip["account_id"] == other);
        came.push(other.unwrap()["reason"].as_str().unwrap().to_owned());
    }
    assert_eq!(came, ["billing_unverified", "metered"]);
}

/// Event: the same, and the other account is on a plan of an organisation, for which the service gives
/// no numbers. A session on it has told some a minute ago, or nobody has. adehq begins the new session
/// by itself, so it goes there only by numbers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_session_goes_to_an_organisations_plan_only_by_numbers_told_just_now() {
    let mut came = Vec::new();
    for told in [true, false] {
        let mut case = Case::new(AccountClient::ClaudeCode).await;
        pack_git(&case.core, true);
        let role = case.working().await;
        let both = [(&case.own, None), (&case.other, None)];
        plan(&case.core, &case.project, &both, &[], true);
        let folder = case.other.home.join("projects/team-fixture");
        fs::create_dir_all(&folder).unwrap();
        let history = folder.join(format!("{}.jsonl", role.launch.session));
        fs::write(history, b"another history\n").unwrap();
        case.since_the_reading(&case.other, Now::Plan);
        on_a_plan_without_numbers(&case.core, &case.other, told);
        *case.answer.lock().unwrap() = Some(ORGANISATION);
        case.own.reading(&case.core, 100, now() + HOUR);
        check_gates(&case.core, &case.project);
        wait("the stop at the limit", || {
            let ended = "SELECT end_reason FROM generations WHERE terminal_id = ?1 AND n = 1";
            let terminal = [role.terminal()["id"].as_str()];
            (case.core.db())
                .query_row(ended, terminal, |row| row.get::<_, Option<String>>(0))
                .unwrap()
        })
        .await;
        // Time for the start that would follow the stop.
        tokio::time::sleep(Duration::from_secs(2)).await;
        let began = terminal_generation(&case.core, role.terminal(), 2).is_some();
        println!("told {told}, a new session began: {began}");
        if began {
            assert_home(&case.launched(), &case.other);
        }
        case.nobody_launched();
        came.push((told, began));
    }
    assert_eq!(came, [(true, true), (false, false)]);
}

/// Event: the same plan without numbers on the lead's own account, and the lead starts another agent
/// there. Somebody asked for that start, so it only needs to be known who pays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_starts_another_agent_on_an_organisations_plan_without_numbers() {
    let mut came = Vec::new();
    for now_stands in [Now::Plan, Now::Key] {
        let (case, mut lead) = a_lead_on_its_own_account().await;
        case.since_the_reading(&case.own, now_stands);
        on_a_plan_without_numbers(&case.core, &case.own, false);
        if now_stands == Now::Plan {
            *case.answer.lock().unwrap() = Some(ORGANISATION);
        }
        let answer = starts_another(&mut lead, &case.project).await;
        println!("{now_stands:?}: {answer}");
        let starts = answer["error"].is_null();
        if starts {
            assert_home(&case.launched(), &case.own);
        }
        case.nobody_launched();
        came.push((now_stands, starts));
    }
    assert_eq!(came, [(Now::Plan, true), (Now::Key, false)]);
}

/// Event: a lead starts another agent, and the client of every account hangs. Each is given its time.
/// Once the time of the whole start is over no further one is asked, so that the lead has its answer
/// before its own call ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_start_asks_no_further_account_once_its_time_is_over() {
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
        fs::write(account.home.join("auth-method"), "open").unwrap();
    }
    core.service().accounts.proofs.age(MINUTE);
    let began = Instant::now();
    let answer = starts_another(&mut lead, &pair.project).await;
    let took = began.elapsed();
    let asked = |account: &Account| {
        fs::read(account.home.join("asked")).map_or(0, |questions| questions.len())
    };
    let asked = accounts.map(asked);
    println!("{asked:?} questions in {took:?}: {answer}");
    assert_eq!(asked.iter().filter(|asked| **asked > 0).count(), 2);
    let error = &answer["error"];
    assert_eq!(error["code"], "conflict", "{answer}");
    assert_eq!(error["details"]["reason"], "sign_in_unanswered", "{answer}");
    assert_eq!(error["retryable"], true, "{answer}");
    assert_no_launch(&core);
    // The clients leave, or the stop of the core would wait for them.
    for account in accounts {
        fs::write(account.home.join("auth-method"), "claude.ai").unwrap();
    }
}

/// Event: a person has chosen an account for the agent, and adehq knows that its client names a key,
/// or nobody knows of extra charges past its plan. The person may start there. Another agent's press
/// starts nobody: the person is asked, with which of the two it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_of_an_agent_on_a_chosen_account_that_costs_money_is_asked_of_the_person() {
    for (row, reason) in [
        (("subscription", "none", Some("api_key")), "api_account"),
        (
            ("subscription", "unknown", Some("claude.ai")),
            "overage_account",
        ),
    ] {
        let (case, mut lead, role) = Case::with_an_agent(AccountClient::ClaudeCode).await;
        let both = [(&case.own, None), (&case.other, None)];
        plan(&case.core, &case.project, &both, &[], false);
        super::super::choice::choose(&case.core, &role.started["role"]["id"], &case.other);
        stands(&case.core, &case.other, row);
        let shown = role.preview(&case.core, &case.project, "new").await;
        println!("{reason}: {shown}");
        let choice = &shown["choice"];
        assert_eq!(choice["account_id"], json!(case.other.id), "{shown}");
        assert_eq!(choice["applies"], true, "{shown}");
        let asked = role.relaunch(&mut lead, 1, json!({})).await;
        println!("{reason}: {asked}");
        assert_eq!(reasons(&asked), json!([reason]), "{asked}");
        case.nobody_launched();
        assert!(terminal_generation(&case.core, role.terminal(), 1).is_some());
    }
}

/// How a start is asked for on the account that the person chose for the agent, or that the one who
/// asks names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Road {
    /// The session goes on where it is.
    Resumed,
    /// A new session on the account where the agent works.
    NewThere,
    /// A new session on another account.
    NewElsewhere,
    /// The agent has been stopped and is started once more.
    StartedAgain,
    /// The session goes to another account, which is a move.
    TakenElsewhere,
    /// A new agent on the account that is named.
    NamedForANewAgent,
    /// The agent in a new session on the account that is named.
    NamedForANewSession,
    /// The session goes on where it is, and that account is named.
    NamedAndResumed,
    /// The session goes to the account that is named.
    NamedAndTakenElsewhere,
    /// A new agent in a project without a plan, on the first account of its list.
    InNoPlan,
    /// The same where the project has no list either, on the default account.
    InNoPlanByDefault,
    /// The session goes on where it is, in a project without a plan.
    InNoPlanResumed,
    /// The agent at work becomes the lead, and its session goes on for that.
    Promoted,
}

const BY_NAME: [Road; 3] = [
    Road::NamedForANewAgent,
    Road::NamedForANewSession,
    Road::NamedAndResumed,
];
/// The account comes from neither the person's choice, nor the plan, nor the one who asks.
const BY_NOBODY: [Road; 4] = [
    Road::InNoPlan,
    Road::InNoPlanByDefault,
    Road::InNoPlanResumed,
    Road::Promoted,
];

impl Road {
    fn account(self, case: &Case) -> &Account {
        match self {
            Self::Resumed
            | Self::NewThere
            | Self::StartedAgain
            | Self::NamedAndResumed
            | Self::InNoPlan
            | Self::InNoPlanResumed
            | Self::Promoted => &case.own,
            _ => &case.other,
        }
    }

    fn by_name(self) -> bool {
        BY_NAME.contains(&self) || self == Self::NamedAndTakenElsewhere
    }

    fn in_no_plan(self) -> bool {
        matches!(
            self,
            Self::InNoPlan | Self::InNoPlanByDefault | Self::InNoPlanResumed
        )
    }

    fn goes_on(self) -> bool {
        matches!(
            self,
            Self::Resumed | Self::NamedAndResumed | Self::InNoPlanResumed
        )
    }
}

/// An agent whose account the person chose, unless the start names one, and what holds there since
/// adehq last heard of it.
async fn chosen(client: AccountClient, road: Road, now_stands: Now) -> (Case, Client, Working) {
    let (mut case, mut lead, role) = Case::with_an_agent(client).await;
    let both = [(&case.own, None), (&case.other, None)];
    plan(&case.core, &case.project, &both, &[], false);
    let account = road.account(&case);
    if road.in_no_plan() {
        leave_the_plan(&mut case, road).await;
    } else if !road.by_name() && road != Road::Promoted {
        super::super::choice::choose(&case.core, &role.started["role"]["id"], account);
    }
    if road == Road::StartedAgain {
        let stopped = lead.mutation("agent.stop", stop(&role.started), Uuid::now_v7());
        ok(&stopped.await);
    }
    case.since_the_reading(road.account(&case), now_stands);
    (case, lead, role)
}

/// The project goes by its list of accounts again, as before it had a plan, or by the default one.
async fn leave_the_plan(case: &mut Case, road: Road) {
    {
        let handle = store(&case.core);
        let _held = handle.lock().unwrap();
        let db = case.core.db();
        let legacy =
            "UPDATE project_account_settings SET plan_mode = 'legacy' WHERE project_id = ?1";
        assert_eq!(db.execute(legacy, [&case.project]).unwrap(), 1);
        if road == Road::InNoPlanByDefault {
            let list = "DELETE FROM project_accounts WHERE project_id = ?1";
            db.execute(list, [&case.project]).unwrap();
        }
    }
    if road == Road::InNoPlanByDefault {
        let default = json!({"account_id": case.other.id});
        ok(&case.owner.req("account.set_default", default).await);
    }
}

/// This start, asked for by `by`.
async fn asks_for(case: &Case, by: &mut Client, role: &Working, road: Road) -> Value {
    let session = match road {
        Road::StartedAgain => {
            let args = json!({"project_id": case.project, "client": case.own.client,
                "role": {"key": "worker", "title": "worker"}, "cwd": {"kind": "project"},
                "control": {"set": "worker"}});
            return by.mutation("agent.start", args, Uuid::now_v7()).await;
        }
        Road::NamedForANewAgent => return case.names(by, "named", &case.other).await,
        Road::InNoPlan | Road::InNoPlanByDefault => {
            let mut args = json!({"project_id": case.project, "client": case.own.client,
                "role": {"key": "another", "title": "another"}, "cwd": {"kind": "project"},
                "control": {"set": "worker"}});
            if case.own.client == AccountClient::Codex {
                args["model"] = json!(SOL);
                args["effort"] = json!("high");
            }
            return by.mutation("agent.start", args, Uuid::now_v7()).await;
        }
        Road::Promoted => {
            let args = json!({"project_id": case.project, "role": {"key": "worker"},
                "control": {"set": "lead"}});
            return by.mutation("agent.start", args, Uuid::now_v7()).await;
        }
        Road::Resumed
        | Road::TakenElsewhere
        | Road::InNoPlanResumed
        | Road::NamedAndResumed
        | Road::NamedAndTakenElsewhere => "resume",
        Road::NewThere | Road::NewElsewhere | Road::NamedForANewSession => "new",
    };
    let mut press = json!({"session": session});
    if road.by_name() {
        let account = road.account(case);
        press["account_id"] = json!(account.id);
        press["client"] = json!(account.client);
    }
    role.relaunch(by, 1, press).await
}

fn asked_who(account: &Account) -> usize {
    fs::read(account.home.join(ASKED_WHO)).map_or(0, |asked| asked.len())
}

/// How often the Claude of the account was asked for the limits.
fn asked_limits(account: &Account) -> usize {
    fs::read(account.home.join(ASKED_LIMITS)).map_or(0, |asked| asked.len())
}

/// Each start that an agent asks for on such an account, by what the client names there now. All rows
/// are compared at the end, so that none hides another.
async fn an_agent_asks(client: AccountClient, roads: &[Road]) {
    let (by_plan, keys) = methods(client);
    let (mut came, mut expected) = (Vec::new(), Vec::new());
    for &road in roads {
        for now_stands in [Now::Key, Now::Silent, Now::Plan] {
            let (case, mut lead, role) = chosen(client, road, now_stands).await;
            let account = road.account(&case);
            let before = asked_who(account);
            let began = Instant::now();
            let answer = asks_for(&case, &mut lead, &role, road).await;
            let took = began.elapsed().as_millis();
            let asked = asked_who(account) - before;
            println!("TOOK {took} ms, {client:?}, {road:?}, {now_stands:?}: asked {asked}");
            println!("{answer}");
            let details = &answer["error"]["details"];
            let outcome = if answer["error"].is_null() {
                assert_account(ok(&answer), account);
                let same = case.launched().session == role.launch.session;
                json!(if same { "goes on" } else { "a new session" })
            } else {
                case.nobody_launched();
                // Whoever is at work was not stopped for a start that did not come.
                let works = terminal_generation(&case.core, role.terminal(), 1).is_some();
                assert_eq!(
                    works,
                    road != Road::StartedAgain,
                    "{road:?}, {now_stands:?}"
                );
                match &details["reasons"] {
                    Value::Null => details["reason"].clone(),
                    reasons => reasons.clone(),
                }
            };
            let stored = said(&case.core, account)[3].clone();
            came.push((road, now_stands, outcome, asked, stored));
            // What Claude Code names is only remembered, and the launch of Codex stores its answer.
            let key = match client {
                AccountClient::Codex => keys[0],
                _ => by_plan,
            };
            let (outcome, stored) = match now_stands {
                // One request names both, and the person is not asked twice.
                Now::Key if road == Road::Promoted => {
                    (json!(["standing_role", "api_account"]), key)
                }
                Now::Key => (json!(["api_account"]), key),
                // There is no plan to keep to, so the person decides.
                Now::Silent if road.in_no_plan() => (json!(["payer_unknown"]), by_plan),
                Now::Silent => (json!("sign_in_unanswered"), by_plan),
                _ if road == Road::Promoted => (json!(["standing_role"]), by_plan),
                _ if road.goes_on() => (json!("goes on"), by_plan),
                _ => (json!("a new session"), by_plan),
            };
            // Without a plan a silent client is asked once more.
            let twice = road.in_no_plan() && now_stands == Now::Silent;
            let asked = 1 + usize::from(twice);
            expected.push((road, now_stands, outcome, asked, Some(stored.to_owned())));
        }
    }
    assert_eq!(came, expected, "{came:#?}");
}

/// Event: a person has chosen the account for the agent, and since adehq last heard of it the account
/// was signed in with a key outside adehq, or its client says nothing. Another agent asks for the
/// start. With a key the person is asked, and a silent client starts nobody.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_of_an_agent_on_the_persons_choice_asks_who_pays_there_now() {
    let roads = [
        Road::Resumed,
        Road::NewThere,
        Road::NewElsewhere,
        Road::StartedAgain,
    ];
    an_agent_asks(AccountClient::ClaudeCode, &roads).await;
}

/// Event: the same with Codex, which is asked for its account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_start_of_an_agent_on_the_persons_choice_asks_who_pays_there_now() {
    let roads = [
        Road::Resumed,
        Road::NewThere,
        Road::NewElsewhere,
        Road::StartedAgain,
    ];
    an_agent_asks(AccountClient::Codex, &roads).await;
}

/// Event: the agent that asks names the account itself. Its word is no consent to pay, so the same
/// holds there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_on_an_account_that_an_agent_names_asks_who_pays_there_now() {
    an_agent_asks(AccountClient::ClaudeCode, &BY_NAME).await;
}

/// Event: the same with Codex.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_start_on_an_account_that_an_agent_names_asks_who_pays_there_now() {
    an_agent_asks(AccountClient::Codex, &BY_NAME).await;
}

/// Event: nobody has chosen or named the account: the project has no plan, or an agent makes a role at
/// work the lead, which starts it once more. The person was not asked about a key there either.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_of_an_agent_on_an_account_that_nobody_named_asks_who_pays_there_now() {
    an_agent_asks(AccountClient::ClaudeCode, &BY_NOBODY).await;
}

/// Event: the same with Codex.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_start_of_an_agent_on_an_account_that_nobody_named_asks_who_pays_there_now() {
    // Only Claude Code proves that its agent stands, so nobody makes a Codex agent at work the lead.
    let roads = [
        Road::InNoPlan,
        Road::InNoPlanByDefault,
        Road::InNoPlanResumed,
    ];
    an_agent_asks(AccountClient::Codex, &roads).await;
}

/// Event: since adehq last heard of the account its sign-in is gone, and only the client knows. A lead
/// starts an agent there: a new one on the account that it names or in a project without a plan, or a
/// new session of one whose account the person chose. The start is refused with the word for an account
/// in which nobody is signed in, and the person is asked nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_starts_nobody_where_only_the_client_knows_that_nobody_is_signed_in() {
    let (mut came, mut expected) = (Vec::new(), Vec::new());
    // Claude Code says so where it is asked for the limits, or only where it is asked for its status.
    for (client, says) in [
        (AccountClient::ClaudeCode, NOBODY),
        (AccountClient::ClaudeCode, "none"),
        (AccountClient::Codex, NOBODY),
    ] {
        for road in [Road::NamedForANewAgent, Road::InNoPlan, Road::NewThere] {
            let (mut case, mut lead, role) = chosen(client, road, Now::Plan).await;
            let account = road.account(&case);
            if client == AccountClient::Codex {
                fs::write(account.home.join(SIGNED_IN_WITH), says).unwrap();
            } else {
                *case.answer.lock().unwrap() = Some(says);
            }
            let by_limits = (client, says) == (AccountClient::ClaudeCode, NOBODY);
            if by_limits {
                // Newer numbers, stored or remembered, would prove the sign-in, and nobody would
                // ask for the limits.
                case.core.service().accounts.proofs.age(2 * MINUTE);
                account.reading_at(&case.core, 20, now() + HOUR, now() - 2 * MINUTE);
            }
            let before = (asked_who(account), asked_limits(account));
            let answer = asks_for(&case, &mut lead, &role, road).await;
            let who = asked_who(account) - before.0;
            let limits = asked_limits(account) - before.1;
            println!("{client:?} says {says}, {road:?}: who {who}, limits {limits}, {answer}");
            let error = &answer["error"];
            // What the client says with its limits is not asked again. On Windows nobody asks a
            // Claude for them (accounts.md 4.1), so there its status says it.
            let windows = ade_platform::host_os() == ade_platform::HostOs::Windows;
            let questions = match (by_limits, windows) {
                (true, false) => (0, Some(1)),
                (true, true) => (1, Some(0)),
                (false, _) => (1, None),
            };
            let reason = error["details"]["reason"].clone();
            let asked = (who, by_limits.then_some(limits));
            came.push((client, says, road, reason, asked));
            expected.push((client, says, road, json!("signed_out"), questions));
            if road != Road::NewThere {
                assert_eq!(error["code"], "account_unusable", "{road:?}: {answer}");
            }
            case.nobody_launched();
            let works = terminal_generation(&case.core, role.terminal(), 1).is_some();
            assert!(works, "{road:?}: the agent at work was stopped");
            let list = case.owner.req("control.approval.list", json!({})).await;
            assert_eq!(ok(&list)["approvals"], json!([]), "{road:?}");
        }
    }
    assert_eq!(came, expected, "{came:#?}");
}

/// Event: the client does not say for long who is signed in, so the command of the agent that asks is
/// cut, and the start is asked for again. `ade` sends the same operation once more, and a command that
/// is typed again has one of its own. One agent starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_that_is_asked_for_again_while_the_client_is_silent_starts_one_agent() {
    for road in [Road::NamedForANewAgent, Road::Resumed] {
        for same in [true, false] {
            let (case, mut cut, role) = chosen(AccountClient::ClaudeCode, road, Now::Plan).await;
            let seat = case.seat.as_ref().unwrap();
            let mut again = case.core.capability(seat).await.0;
            let account = road.account(&case);
            *case.answer.lock().unwrap() = Some(HELD);
            let (op, args) = if road == Road::Resumed {
                ("agent.relaunch", role.args(1, json!({"session": "resume"})))
            } else {
                let named = json!({"project_id": case.project, "client": account.client,
                    "role": {"key": "named", "title": "named"}, "account_id": account.id,
                    "cwd": {"kind": "project"}, "control": {"set": "worker"}});
                ("agent.start", named)
            };
            let first = Uuid::now_v7();
            let second = if same { first } else { Uuid::now_v7() };
            let ask = |id: u32, op_id: Uuid| json!({"t": "req", "id": id, "op": op, "op_id": op_id, "args": args});
            let before = asked_who(account);
            cut.send(&ask(cut.id + 1, first)).await;
            wait("the question to the client", || {
                (asked_who(account) > before).then_some(())
            })
            .await;
            drop(cut);
            // The first start keeps the project's starts in line while it asks. The second has come to
            // the core once it stands in that line too.
            let line = case
                .core
                .service()
                .pty
                .project_role_operations(&case.project);
            let first_alone = Arc::strong_count(&line);
            again.send(&ask(again.id + 1, second)).await;
            wait("the second command in line behind the first", || {
                (Arc::strong_count(&line) > first_alone).then_some(())
            })
            .await;
            drop(line);
            case.nobody_launched();
            *case.answer.lock().unwrap() = Some("claude.ai");
            let answer = again.read().await;
            let asked = asked_who(account) - before;
            println!("{road:?}, the same operation {same}: asked {asked}, {answer}");
            assert_eq!(asked, 1, "{road:?}, the same operation {same}");
            if same {
                assert_account(ok(&answer), account);
            } else {
                let expected = match road {
                    Road::Resumed => "generation_mismatch",
                    _ => "role_running",
                };
                assert_eq!(answer["error"]["code"], expected, "{answer}");
            }
            case.core.launches.recv_timeout(BOUND).unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
            case.nobody_launched();
        }
    }
}

/// Event: in a project without a plan the client of the account hangs, an agent asks for a start and
/// the person allows it. The agent starts, though the client is still silent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_persons_word_starts_an_agent_where_the_client_never_says_who_pays() {
    for client in CLIENTS {
        let road = Road::InNoPlanResumed;
        let (mut case, mut lead, role) = chosen(client, road, Now::Silent).await;
        let args = role.args(1, json!({"session": "resume"}));
        let op = Uuid::now_v7();
        let asked = lead.mutation("agent.relaunch", args.clone(), op).await;
        assert_eq!(reasons(&asked), json!(["payer_unknown"]), "{asked}");
        let approval = asked["error"]["details"]["approval_id"].clone();
        let list = case.owner.req("control.approval.list", json!({})).await;
        let cards = ok(&list)["approvals"].as_array().unwrap().clone();
        let card = cards.iter().find(|card| card["id"] == approval).unwrap();
        let terms = &card["subject"]["terms"];
        assert_eq!(terms["paid_elsewhere"], json!({"kind": "way"}), "{card}");
        let allows = json!({"approval_id": approval, "decision": "approve"});
        ok(&case.owner.req("control.approval.decide", allows).await);
        lead.id += 1;
        let again = json!({"t": "req", "id": lead.id, "op": "agent.relaunch", "op_id": op,
            "approval": {"approval_id": approval}, "args": args});
        lead.send(&again).await;
        let started = lead.read().await;
        println!("{client:?}: {started}");
        assert_account(ok(&started), &case.own);
        assert_eq!(case.launched().session, role.launch.session);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_live_yes_after_stop_can_start_once_outside_the_latest_decisions() {
    use crate::{
        control::approvals::Request,
        store::tasks::millis,
        wire::{common::ErrorCode, control::ControlApprovalSubject},
    };

    async fn submit(lead: &mut Client, args: &Value, op: Uuid, proof: &Value) -> Value {
        lead.id += 1;
        let frame = json!({"t":"req", "id":lead.id, "op":"agent.relaunch", "op_id":op,
            "approval":{"approval_id":proof}, "args":args});
        lead.send(&frame).await;
        lead.read().await
    }

    let (mut case, mut lead, role) = chosen(
        AccountClient::ClaudeCode,
        Road::InNoPlanResumed,
        Now::Silent,
    )
    .await;
    let old_args = role.args(1, json!({"session":"resume"}));
    let new_args = role.args(1, json!({"session":"resume", "grace_ms":1}));
    let (old_op, new_op) = (Uuid::now_v7(), Uuid::now_v7());
    let old = lead
        .mutation("agent.relaunch", old_args.clone(), old_op)
        .await;
    let new = lead
        .mutation("agent.relaunch", new_args.clone(), new_op)
        .await;
    assert_eq!(reasons(&old), json!(["payer_unknown"]));
    assert_eq!(reasons(&new), json!(["payer_unknown"]));
    let old_proof = &old["error"]["details"]["approval_id"];
    let new_proof = &new["error"]["details"]["approval_id"];
    assert_ne!(old_proof, new_proof);

    let decision =
        |proof: &Value, decision: &str| json!({"approval_id":proof, "decision":decision});
    let old_yes = case
        .owner
        .req("control.approval.decide", decision(old_proof, "approve"))
        .await;
    let old_at = millis(ok(&old_yes)["approval"]["decided_at"].as_str().unwrap()).unwrap();
    wait("a clock tick after the first yes", || {
        (now() > old_at).then_some(())
    })
    .await;
    let mut stop_args = stop(&role.started);
    stop_args["stop_now"] = json!(true);
    let stopped = case
        .owner
        .mutation("agent.stop", stop_args, Uuid::now_v7())
        .await;
    assert_eq!(ok(&stopped)["terminal"]["state"], "exited", "{stopped}");
    let held = submit(&mut lead, &old_args, old_op, old_proof).await;
    assert_eq!(
        held["error"]["details"]["reason"], "stopped_by_person",
        "{held}"
    );
    case.nobody_launched();

    let new_yes = case
        .owner
        .req("control.approval.decide", decision(new_proof, "approve"))
        .await;
    let new_card = &ok(&new_yes)["approval"];
    assert_eq!(new_card["state"], "approved");
    let new_at = millis(new_card["decided_at"].as_str().unwrap()).unwrap();
    wait("a clock tick after the second yes", || {
        (now() > new_at).then_some(())
    })
    .await;

    // Give the approval list 51 newer decisions in the same project before submitting the proof.
    // These unrelated requests need no agents or launches.
    let outside = Principal {
        kind: PrincipalKind::Cli,
        via: AuthScheme::CliApproval,
        role_id: None,
        project_id: None,
        generation: None,
        device_id: None,
        set: None,
        session: None,
    };
    let service = case.core.service();
    let store = service.store_handle().unwrap();
    for serial in 0..51 {
        let args = crate::ipc::object(json!({"serial":serial}));
        let request = Request::by_value(&outside, "task.create", &args, None).unwrap();
        let pending = {
            let db = store.lock().unwrap();
            service
                .approvals
                .check(
                    &service,
                    &db,
                    &request,
                    crate::control::approvals::Terms {
                        project: case.project.clone(),
                        subject: ControlApprovalSubject::default(),
                        reasons: request.cli_write(),
                    },
                )
                .err()
                .expect("the unrelated request asks for approval")
        };
        assert_eq!(pending.code, ErrorCode::ApprovalRequired);
        let denied = case
            .owner
            .req(
                "control.approval.decide",
                decision(&pending.details["approval_id"], "deny"),
            )
            .await;
        let card = &ok(&denied)["approval"];
        assert_eq!(card["state"], "denied");
        assert!(millis(card["decided_at"].as_str().unwrap()).unwrap() > new_at);
    }
    let list = case
        .owner
        .req("control.approval.list", json!({"project_id":case.project}))
        .await;
    let cards = ok(&list)["approvals"].as_array().unwrap();
    assert_eq!(cards.len(), 50);
    assert!(cards.iter().all(|card| &card["id"] != new_proof));
    assert!(now() < millis(new_card["expires_at"].as_str().unwrap()).unwrap());

    let wrong = submit(&mut lead, &old_args, old_op, new_proof).await;
    assert_eq!(wrong["error"]["code"], "approval_invalid", "{wrong}");
    assert_eq!(wrong["error"]["details"]["reason"], "mismatch", "{wrong}");
    case.nobody_launched();

    let started = submit(&mut lead, &new_args, new_op, new_proof).await;
    assert_eq!(
        started["ok"], true,
        "the exact live approval must start the held role: {started}"
    );
    assert_eq!(ok(&started)["terminal"]["generation"], 2);
    assert_eq!(case.launched().session, role.launch.session);
    case.nobody_launched();
}

/// Event: an agent names another account for a session that would go on there, and a key pays there
/// by now, or its client does not say who is signed in. No session goes to an account that costs
/// money, whoever is asked, and a silent client is named as the reason. Codex has no such move at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_session_goes_to_an_account_that_an_agent_names_where_a_key_pays_by_now() {
    let road = Road::NamedAndTakenElsewhere;
    for client in CLIENTS {
        for now_stands in [Now::Key, Now::Silent] {
            let (case, mut lead, role) = chosen(client, road, now_stands).await;
            let answer = asks_for(&case, &mut lead, &role, road).await;
            println!("{client:?}, {now_stands:?}: {answer}");
            if client == AccountClient::Codex {
                let reason = &answer["error"]["details"]["reason"];
                assert_eq!(reason, "client_not_yet", "{answer}");
            } else if now_stands == Now::Key {
                assert_eq!(answer["error"]["code"], "metered_target", "{answer}");
            } else {
                let reason = &answer["error"]["details"]["reason"];
                assert_eq!(reason, "sign_in_unanswered", "{answer}");
            }
            case.nobody_launched();
            assert!(terminal_generation(&case.core, role.terminal(), 1).is_some());
        }
    }
}

/// Event: the account goes by the token of a subscription, and the person said that it has no extra
/// charges. An agent names it, and nothing new stands in its way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_by_a_token_starts_as_before_where_an_agent_names_it() {
    for road in BY_NAME {
        let (case, mut lead, role) = chosen(AccountClient::ClaudeCode, road, Now::Token).await;
        let account = road.account(&case);
        Names::Token.written(&case.core, account);
        let answer = asks_for(&case, &mut lead, &role, road).await;
        println!("{road:?}: {answer}");
        assert_account(ok(&answer), account);
        case.launched();
    }
}

/// Event: nobody has said whether the account can charge extra, so an agent's start there waits for
/// the person anyway, where it names no account and where it names the one of a token. Since adehq last
/// heard of the account, it was signed in with a key or its client says nothing. The person sees one
/// request, which tells of the key where there is one, and their yes to it starts the agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_nobody_answered_for_and_a_key_since_make_one_request() {
    let (mut came, mut expected) = (Vec::new(), Vec::new());
    for by_token in [false, true] {
        let (stored, as_before) = if by_token {
            ("oauth_token", Now::Token)
        } else {
            ("claude.ai", Now::Plan)
        };
        for now_stands in [as_before, Now::Key, Now::Silent] {
            let mut case = Case::new(AccountClient::ClaudeCode).await;
            works_on_all(&case.core, &case.project);
            let (_, process) = (case.core)
                .launch(&mut case.owner, &case.project, &case.other.id, "pm", "pm")
                .await;
            let mut lead = case.core.capability(&process).await.0;
            case.seat = Some(process);
            case.since_the_reading(&case.own, now_stands);
            // The lead works on an account that takes nobody without its name.
            let paid = ("subscription", "possible", Some("claude.ai"));
            stands(&case.core, &case.other, paid);
            let open = ("subscription", "unknown", Some(stored));
            stands(&case.core, &case.own, open);
            if by_token {
                Names::Token.written(&case.core, &case.own);
            }

            let mut args = json!({"project_id": case.project, "client": "claude_code",
                "role": {"key": "another", "title": "another"}, "cwd": {"kind": "project"},
                "control": {"set": "worker"}});
            if by_token {
                args["account_id"] = json!(case.own.id);
            }
            let before = asked_who(&case.own);
            let answer = lead
                .mutation("agent.start", args.clone(), Uuid::now_v7())
                .await;
            let asked = asked_who(&case.own) - before;
            println!("by a token {by_token}, {now_stands:?}: asked {asked}, {answer}");
            case.nobody_launched();
            let list = case.owner.req("control.approval.list", json!({})).await;
            let cards = ok(&list)["approvals"].as_array().unwrap().clone();
            let details = &answer["error"]["details"];
            let why = match &details["reasons"] {
                Value::Null => details["reason"].clone(),
                reasons => reasons.clone(),
            };
            came.push((by_token, now_stands, why, asked, cards.len()));
            let (why, requests) = match now_stands {
                Now::Key => (json!(["api_account"]), 1),
                Now::Silent => (json!("sign_in_unanswered"), 0),
                _ => (json!(["overage_account"]), 1),
            };
            expected.push((by_token, now_stands, why, 1, requests));

            let [card] = cards.as_slice() else {
                continue;
            };
            let yes = json!({"approval_id": card["id"], "decision": "approve"});
            ok(&case.owner.req("control.approval.decide", yes).await);
            lead.id += 1;
            let again = json!({"t": "req", "id": lead.id, "op": "agent.start",
                "op_id": Uuid::now_v7(), "approval": {"approval_id": card["id"]}, "args": args});
            lead.send(&again).await;
            let started = lead.read().await;
            println!("after the yes: {started}");
            assert_account(ok(&started), &case.own);
            assert_home(&case.launched(), &case.own);
        }
    }
    assert_eq!(
        came, expected,
        "by a token, what the client says, why, the questions to it, the requests"
    );
}

/// Event: an agent names an account of Antigravity, which can never say who pays. The kind that the
/// person gave it counts, and the start waits for no answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_whose_client_never_says_who_pays_starts_as_before_where_an_agent_names_it() {
    let mut case = Case::new(AccountClient::ClaudeCode).await;
    let mut lead = case.lead().await;
    let (account, _, launches) =
        super::super::failed_answers::agy(&case.core, &mut case.owner).await;
    let both = [(&case.own, None), (&account, None)];
    plan(&case.core, &case.project, &both, &[], false);
    let answer = case.names(&mut lead, "named", &account).await;
    println!("{answer}");
    assert_account(ok(&answer), &account);
    launches.recv_timeout(BOUND).unwrap();
}

async fn named_antigravity_approval(google_cloud: bool, approve: bool) {
    let mut case = Case::new(AccountClient::ClaudeCode).await;
    let mut lead = case.lead().await;
    let (account, silent, launches) = agy(&case.core, &mut case.owner).await;
    plan(
        &case.core,
        &case.project,
        &[(&case.own, None), (&account, None)],
        &[],
        false,
    );
    if google_cloud {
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
    } else {
        silent.store(1, std::sync::atomic::Ordering::Release);
    }
    let args = json!({"project_id": case.project,
        "role": {"key": "named", "title": "Named"},
        "client": account.client, "account_id": account.id, "cwd": {"kind": "project"},
        "control": {"set": "worker"}});
    let op = Uuid::now_v7();
    let asked = lead.mutation("agent.start", args.clone(), op).await;
    assert_eq!(asked["error"]["code"], "approval_required", "{asked}");
    assert_eq!(
        asked["error"]["message"], "The owner must approve this request",
        "{asked}"
    );
    assert_eq!(reasons(&asked), json!(["payer_unknown"]), "{asked}");
    let approval = &asked["error"]["details"]["approval_id"];
    case.nobody_launched();
    assert!(launches.try_recv().is_err());
    let list = case
        .owner
        .req("control.approval.list", json!({"project_id":case.project}))
        .await;
    let card = ok(&list)["approvals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|card| card["id"] == *approval)
        .unwrap();
    assert_eq!(card["state"], "pending", "{card}");
    assert_eq!(card["subject"]["terms"]["account_id"], account.id, "{card}");
    assert_eq!(card["reasons"], json!(["payer_unknown"]), "{card}");
    let payer = &card["subject"]["terms"]["paid_elsewhere"];
    if google_cloud {
        assert_eq!(
            payer,
            &json!({"kind":"way", "path":"~/.gemini/config/config.json"}),
            "{card}"
        );
    } else {
        assert_eq!(payer, &json!({"kind":"way"}), "{card}");
    }
    if approve {
        let yes = json!({"approval_id": approval, "decision": "approve"});
        ok(&case.owner.req("control.approval.decide", yes).await);
        lead.id += 1;
        lead.send(
            &json!({"t": "req", "id": lead.id, "op": "agent.start", "op_id": op,
                "approval": {"approval_id": approval}, "args": args}),
        )
        .await;
        let started = lead.read().await;
        assert_account(ok(&started), &account);
        launches.recv_timeout(BOUND).unwrap();
        case.nobody_launched();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_named_antigravity_account_asks_the_person_before_starting() {
    named_antigravity_approval(false, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_person_can_approve_the_same_silent_named_antigravity_account() {
    named_antigravity_approval(false, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_named_antigravity_account_with_adc_asks_with_the_google_cloud_warning() {
    named_antigravity_approval(true, false).await;
}

/// Event: the session was begun with another provider of Codex, which it keeps whatever the settings
/// say now. An agent asks for it to go on where the person chose, and nobody can say who pays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_session_begun_with_another_provider_is_asked_of_the_person() {
    let client = AccountClient::Codex;
    for road in [Road::Resumed, Road::NamedAndResumed] {
        let (case, mut lead, role) = chosen(client, road, Now::Plan).await;
        let meta = json!({"type": "session_meta",
            "payload": {"id": role.launch.session, "model_provider": "gateway"}});
        let file = format!("rollout-2026-12-18T00-00-00-{}.jsonl", role.launch.session);
        let folder = case.own.home.join("sessions/2026/12/18");
        fs::write(folder.join(file), format!("{meta}\n")).unwrap();
        let answer = asks_for(&case, &mut lead, &role, road).await;
        println!("{road:?}: {answer}");
        assert_eq!(reasons(&answer), json!(["payer_unknown"]), "{answer}");
        case.nobody_launched();
        assert!(terminal_generation(&case.core, role.terminal(), 1).is_some());
    }
}

/// Event: the same, and the session would go to the chosen account from another one. A key takes no
/// session there, and the agent stays where it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_session_of_an_agent_goes_to_the_persons_choice_where_a_key_pays_by_now() {
    let road = Road::TakenElsewhere;
    for now_stands in [Now::Key, Now::Silent] {
        let (case, mut lead, role) = chosen(AccountClient::ClaudeCode, road, now_stands).await;
        let answer = asks_for(&case, &mut lead, &role, road).await;
        println!("{now_stands:?}: {answer}");
        let reason = &answer["error"]["details"]["reason"];
        let expected = match now_stands {
            Now::Key => "billing_unverified",
            _ => "sign_in_unanswered",
        };
        assert_eq!(reason, expected, "{answer}");
        case.nobody_launched();
        assert!(terminal_generation(&case.core, role.terminal(), 1).is_some());
    }
}

/// Event: the same with Codex. Its silence is named as silence, and not as an account that may cost
/// money.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_codex_session_of_an_agent_goes_to_the_persons_choice_where_codex_says_nothing() {
    let road = Road::TakenElsewhere;
    for now_stands in [Now::Key, Now::Silent] {
        let (case, mut lead, role) = chosen(AccountClient::Codex, road, now_stands).await;
        let answer = asks_for(&case, &mut lead, &role, road).await;
        println!("{now_stands:?}: {answer}");
        let reason = &answer["error"]["details"]["reason"];
        let expected = match now_stands {
            Now::Key => "billing_unverified",
            _ => "sign_in_unanswered",
        };
        assert_eq!(reason, expected, "{answer}");
        case.nobody_launched();
        assert!(terminal_generation(&case.core, role.terminal(), 1).is_some());
    }
}

/// Event: a session of Codex would move to another account, at the press of a person or an agent or by
/// adehq itself, and Codex there answers in each of its ways. Each answer has its own refusal. Silence
/// is marked for an agent, whose command names it, and for adehq, which asks again. An account whose
/// numbers are full is refused for them, and its silence is not marked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_answer_of_codex_about_another_account_has_its_own_refusal() {
    use crate::accounts::moves::{BillingCheck, TargetRequest, no_answer};
    const SILENT_AND_FULL: &str = "silent, its numbers full";
    let mut case = Case::new(AccountClient::Codex).await;
    let role = case.working().await;
    let both = [(&case.own, None), (&case.other, None)];
    plan(&case.core, &case.project, &both, &[], false);
    let says = case.other.home.join(SIGNED_IN_WITH);
    let (mut came, mut expected) = (Vec::new(), Vec::new());
    for by in ["a person", "an agent", "adehq"] {
        for answer in [
            "silent",
            SILENT_AND_FULL,
            "apiKey",
            NOBODY,
            ANOTHER_PROVIDER,
            "chatgpt",
        ] {
            // Each reply starts with a confirmed charge answer for the current sign-in.
            ok(&case
                .owner
                .req(
                    "account.update",
                    json!({"account_id":case.other.id,"overage":"none"}),
                )
                .await);
            let used = if answer == SILENT_AND_FULL { 100 } else { 20 };
            case.other.reading(&case.core, used, now() + HOUR);
            if answer == "chatgpt" {
                // The default ChatGPT reply includes the same Plus plan as the stored sign-in.
                fs::remove_file(&says).unwrap();
            } else {
                fs::write(&says, answer).unwrap();
            }
            let silent = ["silent", SILENT_AND_FULL].contains(&answer);
            *case.answer.lock().unwrap() = (!silent).then_some("chatgpt");
            let key = role.started["role"]["id"].as_str().unwrap().to_owned();
            let (source, target) = (case.own.id.clone(), case.other.id.clone());
            let project = case.project.clone();
            let told = case
                .asks_of(&case.other, move |service, _, cwd, billing| {
                    let admitted = service.admit_managed_move_target(&TargetRequest {
                        role_key: &key,
                        source: &source,
                        target: &target,
                        client: AccountClient::Codex,
                        cwd,
                        project: Some(&project),
                        confirm_spend: false,
                        billing: (by == "adehq").then_some(BillingCheck {
                            codex_openai_thread: true,
                            ..billing
                        }),
                        permission: crate::wire::agents::RolePermission::default(),
                        by_hand: by == "a person",
                        by_agent: by == "an agent",
                    });
                    match admitted {
                        Ok(_) => json!("goes there"),
                        Err(refusal) => json!([
                            refusal.code,
                            refusal.details.get("skipped").map(|skip| &skip["reason"]),
                            no_answer(&refusal)
                        ]),
                    }
                })
                .await;
            println!("{by}, {answer}: {told}");
            came.push((by, answer, told));
            let refusal = match answer {
                "silent" if by != "a person" => json!(["no_move_target", "reading_unknown", true]),
                SILENT_AND_FULL if by != "a person" => {
                    json!(["no_move_target", "reading_full", false])
                }
                NOBODY => json!(["no_move_target", "signed_out", false]),
                "chatgpt" => json!("goes there"),
                _ => json!(["metered_target", null, false]),
            };
            expected.push((by, answer, refusal));
        }
    }
    assert_eq!(came, expected, "{came:#?}");
    case.nobody_launched();
}

/// Event: the same key, and the person presses. They chose the account or name it, so nobody is asked
/// anything and the agent starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_persons_own_start_on_their_choice_asks_nobody_who_pays() {
    for road in [
        Road::Resumed,
        Road::NewThere,
        Road::NewElsewhere,
        Road::StartedAgain,
        Road::NamedForANewAgent,
        Road::NamedForANewSession,
        Road::NamedAndResumed,
        Road::InNoPlan,
        Road::InNoPlanByDefault,
        Road::InNoPlanResumed,
    ] {
        let (case, _lead, role) = chosen(AccountClient::ClaudeCode, road, Now::Key).await;
        let account = road.account(&case);
        let before = asked_who(account);
        let mut person = case.core.owner().await;
        let answer = asks_for(&case, &mut person, &role, road).await;
        println!("{road:?}: {answer}");
        assert_account(ok(&answer), account);
        case.launched();
        assert_eq!(asked_who(account), before, "{road:?}");
        assert_said(
            &case.core,
            account,
            ("subscription", "none", Some("claude.ai")),
        );
    }
}

/// Event: the computer restarts, and the agent's own account has the token of the person's
/// subscription. The agent comes back there by itself, as by the plan's own sign-in, where the client
/// names the token now and the settings name it. Where no settings do, or the client names a key or
/// gives no answer, the stored token starts nobody, and the agent's row says why.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_ended_agent_comes_back_on_its_own_token_only_where_the_client_names_it() {
    let token = ("subscription", "none", Some("oauth_token"));
    // What the client says after the restart, whether the token stands in the account's settings,
    // where a person puts it, and what comes of it.
    for (answer, in_settings, held) in [
        ("unread oauth_token", false, Some("billing_route")),
        ("unread oauth_token", true, None),
        ("unread silent", false, Some("sign_in_check")),
        ("unread api_key", false, Some("billing_route")),
    ] {
        let mut case = Case::new(AccountClient::ClaudeCode).await;
        let role = case.working().await;
        reboot_policy(&mut case.owner, &role.started).await;
        plan(&case.core, &case.project, &[(&case.own, None)], &[], false);
        case.without_numbers(token, Some(answer)).await;
        // Numbers of a minute ago would prove the sign-in, and nobody would ask for new ones.
        (case.own).reading_at(&case.core, 20, now() + HOUR, now() - 2 * MINUTE);
        if in_settings {
            let settings = json!({"env": {"CLAUDE_CODE_OAUTH_TOKEN": "fixture"}});
            fs::write(case.own.home.join("settings.json"), settings.to_string()).unwrap();
        }
        let Working {
            started,
            launch,
            peer,
        } = role;
        drop(peer);
        case.core.restart();
        println!("{answer}, in the settings {in_settings}: {held:?}");
        let mut owner = case.core.owner().await;
        match held {
            None => assert_eq!(case.launched().session, launch.session),
            Some("billing_route") => {
                let last = wait_recovery(&mut owner, &case.project, &started, "failed").await;
                assert_eq!(last["reason"], "billing_route", "{last}");
            }
            Some(reason) => {
                let until = Instant::now() + BOUND;
                loop {
                    let args = json!({"project_id": case.project});
                    let listed = owner.req("role.list", args).await;
                    let roles = ok(&listed)["roles"].as_array().unwrap();
                    let role = roles
                        .iter()
                        .find(|role| role["id"] == started["role"]["id"])
                        .unwrap();
                    if role["recovery"]["waiting"] == reason {
                        break;
                    }
                    assert!(Instant::now() < until, "{answer}: {role}");
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        }
        case.nobody_launched();
        assert_said(&case.core, &case.own, token);
    }
}

/// Event: a lead starts a new worker, or a new session of the one that it has.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reading_with_room_begins_no_session_for_an_agent_where_a_key_pays_by_now() {
    for client in CLIENTS {
        for &now_stands in events(client) {
            let (case, mut lead, role) = Case::with_an_agent(client).await;
            case.since_the_reading(&case.own, now_stands);
            let mut args = json!({"project_id": case.project, "client": client,
                "role": {"key": "another", "title": "another"}, "cwd": {"kind": "project"},
                "control": {"set": "worker"}});
            if client == AccountClient::Codex {
                args["model"] = json!(SOL);
                args["effort"] = json!("high");
            }
            let answer = lead.mutation("agent.start", args, Uuid::now_v7()).await;
            println!("{client:?}, {now_stands:?}, another agent: {answer}");
            if now_stands == Now::Plan {
                assert_account(ok(&answer), &case.own);
                case.launched();
            } else {
                case.refused(&answer, now_stands);
            }
            if client == AccountClient::Codex {
                continue;
            }
            let answer = role.relaunch(&mut lead, 1, json!({"session": "new"})).await;
            println!("{client:?}, {now_stands:?}, a new session: {answer}");
            if now_stands == Now::Plan {
                assert_account(ok(&answer), &case.own);
                assert_ne!(case.launched().session, role.launch.session);
            } else {
                case.refused(&answer, now_stands);
                assert!(terminal_generation(&case.core, role.terminal(), 1).is_some());
            }
        }
    }
}

/// Event: an agent comes to the limit of its account, and its session cannot go to the other one,
/// so the plan begins a new session there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reading_with_room_begins_no_session_after_a_stop_where_a_key_pays_by_now() {
    for &now_stands in events(AccountClient::ClaudeCode) {
        let mut case = Case::new(AccountClient::ClaudeCode).await;
        pack_git(&case.core, true);
        let role = case.working().await;
        let both = [(&case.own, None), (&case.other, None)];
        plan(&case.core, &case.project, &both, &[], true);
        let folder = case.other.home.join("projects/team-fixture");
        fs::create_dir_all(&folder).unwrap();
        let history = folder.join(format!("{}.jsonl", role.launch.session));
        fs::write(history, b"another history\n").unwrap();
        case.since_the_reading(&case.other, now_stands);
        case.own.reading(&case.core, 100, now() + HOUR);
        check_gates(&case.core, &case.project);
        if now_stands == Now::Plan {
            let next = case.launched();
            assert_home(&next, &case.other);
            assert_ne!(next.session, role.launch.session);
            continue;
        }
        wait("the stop at the limit", || {
            let ended = "SELECT end_reason FROM generations WHERE terminal_id = ?1 AND n = 1";
            let terminal = [role.terminal()["id"].as_str()];
            (case.core.db())
                .query_row(ended, terminal, |row| row.get::<_, Option<String>>(0))
                .unwrap()
        })
        .await;
        // Time for the start that would follow the stop.
        tokio::time::sleep(Duration::from_secs(2)).await;
        println!("{now_stands:?}: nobody may run");
        case.nobody_launched();
        if now_stands == Now::Silent {
            // Nobody presses and the recovery of the role is off: the core asks again by itself.
            let policies = "SELECT COUNT(*) FROM role_recovery WHERE authority <> 'none'";
            let on = (case.core.db()).query_row(policies, [], |row| row.get::<_, i64>(0));
            assert_eq!(on.unwrap(), 0);
            *case.answer.lock().unwrap() = Some("claude.ai");
            let next = case.launched();
            assert_home(&next, &case.other);
            assert_ne!(next.session, role.launch.session);
        }
    }
}

/// Event: nobody has used the other account for hours, and its client gives no new numbers either,
/// so the choice passes over it before anyone asks who is signed in. It is asked again all the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_reading_beside_a_silent_client_is_asked_for_again() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        // Only the answer about the limits brings new numbers, and nobody asks for them there.
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    // The limits are asked for once a minute at most, and the case asks again after three seconds.
    let often = "reading_min_interval_ms = 1000\n";
    let mut case = Case::configured(AccountClient::ClaudeCode, often).await;
    let role = case.working().await;
    let both = [(&case.own, None), (&case.other, None)];
    plan(&case.core, &case.project, &both, &[], true);
    case.core.service().accounts.proofs.age(MINUTE);
    *case.answer.lock().unwrap() = Some(OLD_NUMBERS);
    (case.other).reading_at(&case.core, 20, now() + HOUR, now() - 3 * HOUR);
    case.own.reading(&case.core, 100, now() + HOUR);
    check_gates(&case.core, &case.project);
    let skip = wait("the wait for the client", || {
        let skipped = "SELECT skipped FROM account_move_blocks
                       WHERE terminal_id = ?1 AND cleared_at IS NULL";
        let skipped: String = (case.core.db())
            .query_row(skipped, [role.terminal()["id"].as_str()], |row| row.get(0))
            .ok()?;
        let skipped: Vec<Value> = serde_json::from_str(&skipped).unwrap();
        (skipped.into_iter()).find(|skip| skip["account_id"] == json!(case.other.id))
    })
    .await;
    println!("the account that is asked again: {skip}");
    assert_eq!(skip["reason"], "reading_unknown", "{skip}");
    assert_eq!(skip["unanswered"]["client"], "claude_code", "{skip}");
    assert!(skip["until"].is_string(), "{skip}");
    case.nobody_launched();

    approve_claude_copy(&case.core, &case.project, &[&case.other]);
    *case.answer.lock().unwrap() = Some("claude.ai");
    let next = case.launched();
    assert_resume(&next, &case.other, &role.launch);
}

/// Event: the same in a folder with an organisation's settings, where no question about the limits is
/// put. Who is signed in is asked beside a client that is only introduced. A key, a key of the project
/// and silence start nobody; the plan goes on in its session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_without_the_question_about_the_limits_is_asked_who_pays() {
    for now_stands in [Now::Key, Now::ProjectKey, Now::Silent, Now::Plan] {
        let (case, mut lead, role) = Case::with_an_agent(AccountClient::ClaudeCode).await;
        fs::write(case.own.home.join("remote-settings.json"), "{}").unwrap();
        case.since_the_reading(&case.own, now_stands);
        let press = json!({"session": "resume"});
        let answer = role.relaunch(&mut lead, 1, press).await;
        println!("{now_stands:?}: {answer}");
        if now_stands == Now::Plan {
            assert_account(ok(&answer), &case.own);
            assert_eq!(case.launched().session, role.launch.session);
        } else {
            case.refused(&answer, now_stands);
        }
    }
}

/// Event: the core has asked in such a folder by an announced reset, and the client has named a key.
/// That word stops every start that nobody pressed, whichever road heard it, until the client names
/// the plan again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_that_the_client_named_on_one_road_starts_nobody_on_the_others() {
    let (case, mut lead, role) = Case::with_an_agent(AccountClient::ClaudeCode).await;
    fs::write(case.own.home.join("remote-settings.json"), "{}").unwrap();
    case.since_the_reading(&case.own, Now::Key);
    assert_eq!(case.asks_by_the_time().await, Err((false, "billing_route")));
    let by_plan = ("subscription", "none", Some("claude.ai"));
    assert_said(&case.core, &case.own, by_plan);

    for session in ["resume", "new"] {
        let answer = role
            .relaunch(&mut lead, 1, json!({"session": session}))
            .await;
        println!("{session}: {answer}");
        case.refused(&answer, Now::Key);
    }
    let args = json!({"project_id": case.project, "client": "claude_code",
        "role": {"key": "another", "title": "another"}, "cwd": {"kind": "project"},
        "control": {"set": "worker"}});
    let answer = lead.mutation("agent.start", args, Uuid::now_v7()).await;
    println!("another agent: {answer}");
    case.refused(&answer, Now::Key);
    // An account that an agent names is the person's to allow.
    let named = case.names(&mut lead, "named", &case.own).await;
    assert_eq!(reasons(&named), json!(["api_account"]), "{named}");
    case.nobody_launched();

    *case.answer.lock().unwrap() = Some("claude.ai");
    assert_eq!(case.asks_by_the_time().await, Ok(()));
    let answer = role
        .relaunch(&mut lead, 1, json!({"session": "resume"}))
        .await;
    assert_account(ok(&answer), &case.own);
    assert_eq!(case.launched().session, role.launch.session);
}

/// Event: the client ends the question about the limits without a word that adehq knows. It has run
/// in the folder then, so it is asked who is signed in. A client that does not say it starts nobody:
/// the stored word does not speak for it, and the start can be tried again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unreadable_limits_leave_the_word_to_the_question_who_is_signed_in() {
    // A version whose answer stopped the question once is not asked for the limits again.
    for blocked in [false, true] {
        for (told, now_stands) in [
            ("unread api_key", Now::Key),
            ("unread silent", Now::Silent),
            ("unread claude.ai", Now::Plan),
        ] {
            let (case, mut lead, role) = Case::with_an_agent(AccountClient::ClaudeCode).await;
            if blocked {
                let handle = store(&case.core);
                let mut store = handle.lock().unwrap();
                (store.block_claude_usage_probe(&case.own.id, "2.1.341")).unwrap();
            }
            // Numbers of a minute ago would prove the sign-in, and nobody would ask for new ones.
            case.core.service().accounts.proofs.age(2 * MINUTE);
            let ago = now() - 2 * MINUTE;
            case.own.reading_at(&case.core, 20, now() + HOUR, ago);
            let press = || json!({"session": "resume"});
            if now_stands != Now::Plan {
                *case.answer.lock().unwrap() = Some(told);
                let answer = role.relaunch(&mut lead, 1, press()).await;
                println!("blocked {blocked}, {told}: {answer}");
                case.refused(&answer, now_stands);
                assert!(terminal_generation(&case.core, role.terminal(), 1).is_some());
            }
            // The same press goes on as soon as the client names the plan.
            *case.answer.lock().unwrap() = Some("unread claude.ai");
            let answer = role.relaunch(&mut lead, 1, press()).await;
            println!("blocked {blocked}, the plan after {told}: {answer}");
            assert_account(ok(&answer), &case.own);
            assert_eq!(case.launched().session, role.launch.session);
            let asked = !blocked && ade_platform::host_os() != ade_platform::HostOs::Windows;
            assert_eq!(case.own.home.join(GAVE_UNREAD).exists(), asked);
        }
    }
}

/// Event: the client names a plan of an organisation, for which the service gives no numbers. A plan
/// pays there and no key, so what the person said of extra charges decides, as for any other plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn on_a_plan_of_an_organisation_the_persons_word_on_extra_charges_decides() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        // Only the answer about the limits names such a plan, and nobody asks for them there.
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    let mut came = Vec::new();
    for overage in ["none", "possible", "unknown"] {
        let (case, mut lead, role) = Case::with_an_agent(AccountClient::ClaudeCode).await;
        // Numbers of a minute ago would prove the sign-in, and nobody would ask for new ones.
        case.core.service().accounts.proofs.age(2 * MINUTE);
        let ago = now() - 2 * MINUTE;
        (case.own).reading_at(&case.core, 20, now() + HOUR, ago);
        *case.answer.lock().unwrap() = Some(ORGANISATION);
        {
            let handle = store(&case.core);
            let _held = handle.lock().unwrap();
            let word = "UPDATE accounts SET overage = ?2 WHERE id = ?1";
            let said = case.core.db().execute(word, params![case.own.id, overage]);
            assert_eq!(said.unwrap(), 1);
        }
        let answer = case.asks_who_pays().await;
        println!("{overage}: {answer:?}");
        let may_start = answer.is_ok();
        if may_start {
            assert!(case.own.home.join(GAVE_AN_ORGANISATION).exists());
        }

        let press = json!({"session": "resume"});
        let answer = role.relaunch(&mut lead, 1, press).await;
        println!("{overage}: {answer}");
        let started = answer["error"].is_null();
        if started {
            assert_account(ok(&answer), &case.own);
            assert_eq!(case.launched().session, role.launch.session);
        } else {
            case.nobody_launched();
        }
        came.push((overage, may_start, started));
    }
    // Every row is told, so that none hides another.
    let expected = [
        ("none", true, true),
        ("possible", false, false),
        ("unknown", false, false),
    ];
    assert_eq!(came, expected, "the word, the question, an agent's press");
}

/// Event: the account is on a plan of an organisation, and its session has told numbers since, so its
/// client has run there. The person has signed it in with a key outside adehq after that. An agent's
/// press asks who is signed in there as on any plan (accounts.md 4.1).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_whose_numbers_a_session_told_is_asked_who_pays() {
    let mut came = Vec::new();
    for now_stands in [Now::Key, Now::Silent, Now::Plan] {
        let (case, mut lead, role) = Case::with_an_agent(AccountClient::ClaudeCode).await;
        case.since_the_reading(&case.own, now_stands);
        on_a_plan_without_numbers(&case.core, &case.own, true);
        let another = json!({"project_id": case.project, "client": "claude_code",
            "role": {"key": "another", "title": "another"}, "cwd": {"kind": "project"},
            "control": {"set": "worker"}});
        let another = lead.mutation("agent.start", another, Uuid::now_v7()).await;
        let resumed = role
            .relaunch(&mut lead, 1, json!({"session": "resume"}))
            .await;
        for (press, answer) in [("another agent", another), ("its own session", resumed)] {
            println!("{now_stands:?}, {press}: {answer}");
            let outcome = if answer["error"].is_null() {
                assert_home(&case.launched(), &case.own);
                "starts"
            } else if answer["error"]["details"]["reason"] == "sign_in_unanswered" {
                "waits"
            } else {
                "refused"
            };
            came.push((now_stands, press, outcome));
        }
        case.nobody_launched();
    }
    // Every row is told, so that none hides another.
    let expected = [
        (Now::Key, "another agent", "refused"),
        (Now::Key, "its own session", "refused"),
        (Now::Silent, "another agent", "waits"),
        (Now::Silent, "its own session", "waits"),
        (Now::Plan, "another agent", "starts"),
        (Now::Plan, "its own session", "starts"),
    ];
    assert_eq!(came, expected);
}

/// Event: the same plan, and no session has told a number since. The client is asked who pays all the
/// same. A key, a key of the project and silence start nobody, the plan does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_of_an_organisation_without_told_numbers_is_asked_who_pays() {
    for now_stands in [Now::Key, Now::ProjectKey, Now::Silent, Now::Plan] {
        let case = Case::new(AccountClient::ClaudeCode).await;
        case.since_the_reading(&case.own, now_stands);
        on_a_plan_without_numbers(&case.core, &case.own, false);
        let answer = case.asks_who_pays().await;
        println!("{now_stands:?}: {answer:?}");
        assert_eq!(answer.is_ok(), now_stands == Now::Plan, "{answer:?}");
    }
}

/// Qwen Code has no report of who pays, so its settings are read: the project's own can choose a
/// provider with a key over the account's subscription.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_qwen_session_goes_on_for_an_agent_where_the_projects_settings_choose_a_key() {
    let mut case = Case::new(AccountClient::ClaudeCode).await;
    let mut lead = case.lead().await;
    let program = case
        .core
        .root
        .path()
        .canonicalize()
        .unwrap()
        .join("bin/qwen");
    fs::write(&program, "").unwrap();
    let (send, launches) = mpsc::channel();
    case.core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args: Vec<String>| {
            if args == ["--version"] {
                ctx.write_out(b"0.31.1\n").unwrap();
                return;
            }
            let session = (args.windows(2))
                .find(|pair| matches!(pair[0].as_str(), "--session-id" | "--resume"));
            let launch = Launch {
                pid: ctx.pid(),
                env: ctx.environment().clone(),
                session: session.unwrap()[1].clone(),
                args,
                input_bytes: Default::default(),
            };
            send.send(launch).unwrap();
            while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                ctx.next_event(true, BOUND)
            {}
        }),
    );
    let client = AccountClient::QwenCode;
    let own = Account::register(&case.core, &mut case.owner, "qwen", client, false).await;
    plan(&case.core, &case.project, &[(&own, None)], &[], false);
    let args = json!({"project_id": case.project, "role": {"key": "qwen", "title": "qwen"},
        "client": client, "account_id": own.id, "cwd": {"kind": "project"},
        "control": {"set": "worker"}});
    let started = (case.owner)
        .mutation("agent.start", args, Uuid::now_v7())
        .await;
    let started = ok(&started).clone();
    let terminal = started["terminal"].clone();
    let launch = launches.recv_timeout(BOUND).unwrap();

    let folder = own.home.join("projects/-fixture/chats");
    fs::create_dir_all(&folder).unwrap();
    let record = folder.join(format!("{}.jsonl", launch.session));
    let line = json!({"uuid": Uuid::now_v7(), "sessionId": launch.session, "type": "user",
        "timestamp": timestamp(now()), "message": {"role": "user", "parts": [{"text": "Fix it"}]}});
    fs::write(&record, format!("{line}\n")).unwrap();
    let payload = json!({"hook_event_name": "SessionStart", "session_id": launch.session,
        "source": "startup", "transcript_path": record});
    let report = serde_json::from_value(json!({
        "terminal_id": terminal["id"], "generation": terminal["generation"],
        "source": "qwen_hook", "event": "SessionStart", "payload_bytes": payload.to_string().len(),
        "payload": payload, "truncated": false,
    }))
    .unwrap();
    let service = case.core.service();
    service.pty.adapter_report(&service, &report, None);
    wait("the session that can be resumed", || {
        (adapter(&case.core, &terminal)?["binding"]["session"]["resumable"] == true).then_some(())
    })
    .await;
    // The account was named for the first start. From here on the plan decides.
    {
        let handle = store(&case.core);
        let _held = handle.lock().unwrap();
        let forget = "DELETE FROM role_accounts WHERE role_id = ?1";
        let role = started["role"]["id"].as_str();
        assert_eq!(case.core.db().execute(forget, [role]).unwrap(), 1);
    }
    let folder = case.core.root.path().join("team/.qwen");
    fs::create_dir_all(&folder).unwrap();
    let settings = folder.join("settings.json");
    let chooses = json!({"security": {"auth": {"selectedType": "openai"}}});
    fs::write(&settings, chooses.to_string()).unwrap();
    let args = json!({"role_id": started["role"]["id"], "expect_generation": 1, "grace_ms": 0,
        "session": "resume"});
    let answer = lead
        .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
        .await;
    println!("the project chooses a key: {answer}");
    assert!(answer["error"].is_object(), "{answer}");
    assert!(launches.try_recv().is_err());
    assert!(terminal_generation(&case.core, &terminal, 1).is_some());

    fs::remove_file(settings).unwrap();
    let answer = lead.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    println!("the subscription: {answer}");
    assert_account(ok(&answer), &own);
    assert_eq!(
        launches.recv_timeout(BOUND).unwrap().session,
        launch.session
    );
}
