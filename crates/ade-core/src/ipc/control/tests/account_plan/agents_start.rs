//! A start that no person pressed, on an account whose folder adehq never asks for the limits: the
//! client says first who pays (docs/contracts/accounts.md 5.3). A key can have been signed in there
//! outside adehq, and only the client knows of it.
use super::*;

/// Claude Code is never asked for its limits here, and says `method` from now on when it is asked
/// who is signed in. `silent`: it gives no answer.
fn signed_in(account: &Account, method: &str) {
    fs::write(account.home.join("remote-settings.json"), "{}").unwrap();
    fs::write(account.home.join("auth-method"), method).unwrap();
}

/// How often it was asked who is signed in.
fn questions(account: &Account) -> usize {
    fs::read(account.home.join("asked")).map_or(0, |asked| asked.len())
}

/// The way of paying that the account has stored.
fn stored(core: &Core, account: &Account) -> Option<String> {
    let method = "SELECT json_extract(sign_in, '$.method') FROM accounts WHERE id = ?1";
    (core.db())
        .query_row(method, [&account.id], |row| row.get(0))
        .unwrap()
}

/// The accounts of a plan, in its order, and an agent that starts others. That one runs on an
/// account of its own, outside the plan.
struct Team {
    core: Core,
    lead: Client,
    project: String,
    accounts: Vec<Account>,
}

impl Team {
    async fn new(methods: &[&str]) -> Self {
        let config = "recovery_retry_ms = 10\nreading_min_interval_ms = 1000\n";
        let settings = Some(SAFE_CLAUDE_MANAGED_SETTINGS);
        let core = Core::start_fixture(FakeContainment::Cgroup, config, settings);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let client = AccountClient::ClaudeCode;
        let seat = Account::register(&core, &mut owner, "seat", client, false).await;
        seat.reading(&core, 20, now() + 3_600_000);
        let (_, process) = (core.launch(&mut owner, &project, &seat.id, "pm", "pm")).await;
        let (lead, _) = core.capability(&process).await;
        let mut accounts = Vec::new();
        for (at, method) in methods.iter().enumerate() {
            let name = format!("account-{at}");
            let account = Account::register(&core, &mut owner, &name, client, false).await;
            account.reading(&core, 20, now() + 3_600_000);
            assert_eq!(stored(&core, &account).as_deref(), Some("claude.ai"));
            signed_in(&account, method);
            accounts.push(account);
        }
        let order: Vec<_> = accounts.iter().map(|account| (account, None)).collect();
        plan(&core, &project, &order, &[], false);
        Self {
            core,
            lead,
            project,
            accounts,
        }
    }

    /// The agent starts another one, by the plan or on the account it names.
    async fn starts(&mut self, key: &str, named: Option<usize>) -> Value {
        let mut args = json!({"project_id": self.project, "role": {"key": key, "title": key},
            "client": "claude_code", "cwd": {"kind": "project"}, "control": {"set": "worker"}});
        if let Some(at) = named {
            args["account_id"] = json!(self.accounts[at].id);
        }
        self.lead
            .mutation("agent.start", args, Uuid::now_v7())
            .await
    }

    fn asked(&self) -> Vec<usize> {
        self.accounts.iter().map(questions).collect()
    }

    /// The last answers count no more.
    fn later(&self) {
        self.core.service().accounts.signed_in.age(120_000);
    }
}

#[track_caller]
fn assert_unanswered(response: &Value, account: &Account) {
    let error = &response["error"];
    assert_eq!(error["code"], "account_unusable", "{response}");
    assert_eq!(error["retryable"], true, "{response}");
    let details = &error["details"];
    assert_eq!(details["reason"], "billing_unverified", "{response}");
    assert_eq!(details["account_id"], account.id, "{response}");
}

/// Event: an agent starts another one and names the account. A key is asked of the person first,
/// and the account says from then on that a key pays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_names_an_account_starts_no_key_that_only_the_client_knows() {
    let mut team = Team::new(&["api_key", "claude.ai"]).await;
    let refused = team.starts("paid", Some(0)).await;
    assert_eq!(refused["error"]["code"], "approval_required", "{refused}");
    let reasons = &refused["error"]["details"]["reasons"];
    assert_eq!(*reasons, json!(["api_account"]));
    assert_no_launch(&team.core);
    assert_eq!(
        stored(&team.core, &team.accounts[0]).as_deref(),
        Some("api_key")
    );
    // By the plan's own sign-in the same press starts at once.
    let started = team.starts("free", Some(1)).await;
    assert_account(ok(&started), &team.accounts[1]);
    assert_home(&last_launch(&team.core), &team.accounts[1]);
    // A key is asked for again in the account's own folder, to know that no settings of the project
    // brought it.
    assert_eq!(team.asked(), [2, 1]);
}

/// Event: the client named the plan for an agent's start, and that start then waited ten seconds
/// before its last locks, or behind them. The person has put in a key outside adehq meanwhile. Nothing
/// is started on it, by name or by the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_word_about_the_plan_outlives_a_key_for_an_agents_start() {
    let mut all = Vec::new();
    for named in [Some(0), None] {
        for waits in [vec![10_000], vec![0, 10_000]] {
            let mut team = Team::new(&["claude.ai>api_key"]).await;
            let id = &team.accounts[0].id;
            let later = waits.iter().map(|ms| (id.clone(), *ms));
            crate::supervisor::duty::LATER.lock().unwrap().extend(later);
            let refused = team.starts("worker", named).await;
            let started = team.core.launches.try_iter().count();
            let asked = team.asked();
            eprintln!(
                "ran: an agent's start that waited, named {named:?}, {waits:?}: {started} started, \
                 asked {asked:?}, {}",
                refused["error"]
            );
            assert!(refused["error"].is_object(), "{refused}");
            all.push(started);
        }
    }
    assert_eq!(all, [0; 4]);
}

/// Event: the same, and the client gives no answer. Nothing starts and the agent hears why. A later
/// press goes by the answer that has come.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_names_a_silent_account_hears_so_and_can_try_again() {
    let mut team = Team::new(&["silent"]).await;
    let refused = team.starts("worker", Some(0)).await;
    assert_unanswered(&refused, &team.accounts[0]);
    assert_no_launch(&team.core);
    assert_eq!(
        stored(&team.core, &team.accounts[0]).as_deref(),
        Some("claude.ai")
    );
    signed_in(&team.accounts[0], "claude.ai");
    team.later();
    let started = team.starts("worker", Some(0)).await;
    assert_account(ok(&started), &team.accounts[0]);
    assert_home(&last_launch(&team.core), &team.accounts[0]);
    assert_eq!(team.asked(), [2]);
}

/// Event: an agent starts another one by the plan. The plan asks only the account it has chosen,
/// and passes over a key and a client without an answer. The silent one stays in the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_plan_passes_over_a_key_and_a_silent_client_and_asks_nobody_else() {
    let mut team = Team::new(&["api_key", "silent", "claude.ai", "claude.ai"]).await;
    let started = team.starts("one", None).await;
    assert_account(ok(&started), &team.accounts[2]);
    assert_home(&last_launch(&team.core), &team.accounts[2]);
    assert_eq!(team.asked(), [2, 1, 1, 0]);
    let known = [0, 1].map(|at| stored(&team.core, &team.accounts[at]));
    assert_eq!(
        known.each_ref().map(Option::as_deref),
        [Some("api_key"), Some("claude.ai")]
    );
    signed_in(&team.accounts[1], "claude.ai");
    team.later();
    let started = team.starts("two", None).await;
    assert_account(ok(&started), &team.accounts[1]);
    assert_eq!(team.asked(), [2, 2, 1, 0]);
}

/// Event: no client of the plan gives an answer. One press asks three of them and starts nothing,
/// and the next one goes on with the fourth.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_press_by_the_plan_asks_three_accounts_at_most() {
    let mut team = Team::new(&["silent", "silent", "silent", "silent"]).await;
    let refused = team.starts("worker", None).await;
    assert_unanswered(&refused, &team.accounts[0]);
    assert_eq!(team.asked(), [1, 1, 1, 0]);
    assert_no_launch(&team.core);
    signed_in(&team.accounts[3], "claude.ai");
    let started = team.starts("worker", None).await;
    assert_account(ok(&started), &team.accounts[3]);
    assert_eq!(team.asked()[3], 1);
}

/// Event: an agent starts another one again, with a new session, after a key has been signed in on
/// its account. The plan takes the other account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_restart_of_another_goes_by_what_the_client_says_now() {
    let mut team = Team::new(&["claude.ai", "claude.ai"]).await;
    let started = team.starts("worker", None).await;
    let started = ok(&started).clone();
    assert_account(&started, &team.accounts[0]);
    let launch = last_launch(&team.core);
    let _peer = verified_claude(&team.core, &started["terminal"], &launch, false).await;
    signed_in(&team.accounts[0], "api_key");
    team.later();
    let args = json!({"role_id": started["role"]["id"], "expect_generation": 1, "grace_ms": 0,
        "session": "new"});
    let again = (team.lead)
        .mutation("agent.relaunch", args, Uuid::now_v7())
        .await;
    assert_account(ok(&again), &team.accounts[1]);
    assert_home(&last_launch(&team.core), &team.accounts[1]);
    assert_no_launch(&team.core);
    assert_eq!(team.asked(), [3, 1]);
}

/// Event: a worker's next task waits for the end of its turn, and by then the client gives no
/// answer. The task stays in the queue, and starts by the plan's own sign-in once that is told. A key
/// gives it back without a start, also when the person gave the task: nobody presses at its start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_task_waits_for_the_word_of_a_silent_client_and_starts_no_key() {
    for (method, by_person) in [("claude.ai", false), ("api_key", false), ("api_key", true)] {
        let mut team = Team::new(&["claude.ai"]).await;
        let started = team.starts("worker", Some(0)).await;
        let started = ok(&started).clone();
        let launch = last_launch(&team.core);
        let terminal = started["terminal"].clone();
        let mut peer = verified_claude(&team.core, &terminal, &launch, false).await;
        let (mut worker, _) = team.core.capability(&launch).await;
        let task = json!({"project_id": team.project, "kind": "research", "title": "Count"});
        let created = team
            .lead
            .mutation("task.create", task, Uuid::now_v7())
            .await;
        let task = ok(&created)["task"]["id"].clone();
        let gives = json!({"task_id": task, "purpose": "work",
            "to": {"kind": "role", "role_id": started["role"]["id"]}});
        let given = (team.lead)
            .mutation("task.dispatch", gives.clone(), Uuid::now_v7())
            .await;
        ok(&given);
        let hand_in = json!({"task_id": task, "result": "ready", "summary": "Ready",
            "report": "Two rows"});
        ok(&worker
            .mutation("task.return", hand_in, Uuid::now_v7())
            .await);
        let mut owner = team.core.owner().await;
        let gives_it = if by_person {
            &mut owner
        } else {
            &mut team.lead
        };
        let queued = gives_it
            .mutation("task.dispatch", gives, Uuid::now_v7())
            .await;
        let state = &ok(&queued)["queued_dispatch"]["state"];
        assert_eq!(*state, "queued", "{queued}");

        signed_in(&team.accounts[0], "silent");
        team.later();
        let before = questions(&team.accounts[0]);
        let stop = json!({"hook_event_name": "Stop", "session_id": launch.session});
        hook(&mut peer, &terminal, "Stop", stop).await;
        report_idle(&mut peer, &terminal, &launch).await;
        wait("a question for the queued task", || {
            (questions(&team.accounts[0]) > before).then_some(())
        })
        .await;
        let state = || -> String {
            let row = "SELECT state FROM task_dispatch_queue";
            team.core.db().query_row(row, [], |row| row.get(0)).unwrap()
        };
        assert_eq!(state(), "queued", "{method}");
        assert_no_launch(&team.core);

        signed_in(&team.accounts[0], method);
        team.later();
        if method == "claude.ai" {
            assert_eq!(last_launch(&team.core).session, launch.session);
        } else {
            wait("the end of the queued task", || {
                (state() != "queued").then_some(())
            })
            .await;
            assert_no_launch(&team.core);
        }
        eprintln!("ran: a queued task, by the person {by_person}, then {method}");
    }
}
