//! A client that somebody chose for a start (pick.md, "A start on a chosen client"): the plan picks
//! within it, or the start is refused. The plan and the kind's table prefer Codex in these cases.
use super::{
    choice::{Working, choose},
    holds::{store, write_hold},
    keep_model::{CLAUDE, HOUR, OPUS, SOL, assert_on, policy},
    *,
};

const SONNET: &str = "claude-sonnet-5-5";

/// A Codex account before two Claude ones, all with room.
pub(super) struct Mixed {
    pub(super) claude: Pair,
    pub(super) codex: Account,
    pub(super) launches: mpsc::Receiver<Launch>,
}

impl Mixed {
    pub(super) async fn new(core: &Core, owner: &mut Client) -> Self {
        let launches = fake_codex(core);
        let claude = Pair::claude(core, owner, false).await;
        let codex = Account::register(core, owner, "codex", AccountClient::Codex, false).await;
        codex.catalogue(&[SOL]);
        codex.reading(core, 20, now() + HOUR);
        let mixed = Self {
            claude,
            codex,
            launches,
        };
        mixed.codex_first(core);
        mixed
    }

    fn codex_first(&self, core: &Core) {
        let accounts = [&self.codex, &self.claude.first, &self.claude.second];
        let accounts = accounts.map(|account| (account, None));
        plan(core, &self.claude.project, &accounts, &[], true);
    }

    pub(super) fn start(&self, extra: Value) -> Value {
        let mut args = json!({"project_id":self.claude.project,
            "role":{"key":"worker","title":"worker"}, "client":CLAUDE,
            "cwd":{"kind":"project"}, "control":{"set":"worker"}});
        for (name, value) in extra.as_object().unwrap() {
            args[name] = value.clone();
        }
        args
    }

    /// The start is refused for lack of an account of the client, at the first press and when the
    /// same operation comes again. Nothing runs, and the answer names no other client.
    async fn refused(&self, core: &Core, owner: &mut Client, extra: Value, client: &str) -> Value {
        let (args, op) = (self.start(extra), Uuid::now_v7());
        let before = generations(core);
        let first = owner.mutation("agent.start", args.clone(), op).await;
        let again = owner.mutation("agent.start", args, op).await;
        for response in [&first, &again] {
            let error = &response["error"];
            assert_eq!(error["code"], "no_account", "{response}");
            assert_eq!(error["details"]["client"], client, "{response}");
            let candidates = error["details"]["candidates"].as_array().unwrap();
            assert!(!candidates.is_empty(), "{response}");
            for candidate in candidates {
                assert_eq!(candidate["client"], client, "{response}");
            }
        }
        assert_eq!(first["error"]["details"], again["error"]["details"]);
        assert_eq!(generations(core), before);
        assert_no_launch(core);
        assert!(self.launches.try_recv().is_err());
        first["error"]["details"].clone()
    }
}

fn generations(core: &Core) -> i64 {
    core.db()
        .query_row("SELECT COUNT(*) FROM generations", [], |row| row.get(0))
        .unwrap()
}

/// No model was weighed: one row with the client and the reason.
fn assert_unweighed(details: &Value, client: &str, reason: &str) {
    assert_eq!(details["reason"], reason, "{details}");
    assert!(details["retry_at"].is_null(), "{details}");
    let row = json!({"account_id":null, "client":client, "model":null, "effort":null,
        "reasons":[reason]});
    assert_eq!(details["candidates"], json!([row]));
}

/// Event: a person picks Claude Code in the form and leaves the account to the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_runs_on_the_chosen_client_while_the_plan_prefers_another() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let mixed = Mixed::new(&core, &mut owner).await;
    let project = &mixed.claude.project;

    let mut picker = directory_test_picker(&core).await;
    let asked = json!({"project_id":project, "target":"new_agent"});
    let shown = picker.req("account.plan.preview", asked.clone()).await;
    assert_eq!(ok(&shown)["next"]["account_id"], mixed.codex.id, "{shown}");
    let mut chosen = asked;
    chosen["client"] = json!(CLAUDE);
    let shown = picker.req("account.plan.preview", chosen).await;
    let next = &ok(&shown)["next"];
    assert_eq!(next["account_id"], mixed.claude.first.id, "{shown}");
    assert_eq!(next["model"], SONNET, "{shown}");

    let shown = json!({"client_chosen":true, "expect_account_id":next["account_id"]});
    let (args, op) = (mixed.start(shown), Uuid::now_v7());
    let response = owner.mutation("agent.start", args.clone(), op).await;
    let started = ok(&response);
    assert_account(started, &mixed.claude.first);
    let launch = last_launch(&core);
    assert_home(&launch, &mixed.claude.first);
    assert_on(&core, started, &launch, [SONNET, "high"]).await;

    // The same operation again is the same start.
    let again = owner.mutation("agent.start", args, op).await;
    assert_eq!(ok(&again)["role"]["id"], started["role"]["id"]);
    assert_eq!(ok(&again)["terminal"]["id"], started["terminal"]["id"]);
    assert_eq!(generations(&core), 1);
    assert_no_launch(&core);

    // Nobody chose the client: the plan takes the one it prefers.
    let other = json!({"role":{"key":"other","title":"other"}});
    let response = owner
        .mutation("agent.start", mixed.start(other), Uuid::now_v7())
        .await;
    assert_account(ok(&response), &mixed.codex);
    let launch = mixed.launches.recv_timeout(BOUND).unwrap();
    assert_model(&launch, SOL);
}

/// Event: the caller names no client, because it has no preference.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_without_a_client_takes_the_plans_and_needs_one_without_a_plan() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let mixed = Mixed::new(&core, &mut owner).await;
    let mut args = mixed.start(json!({}));
    args.as_object_mut().unwrap().remove("client");

    let bare = core.project("bare");
    let account = &mixed.claude.first.id;
    for (named, value) in [
        ("project_id", json!(bare)),
        ("model", json!(OPUS)),
        ("account_id", json!(account)),
        ("client_chosen", json!(true)),
    ] {
        let mut args = args.clone();
        args[named] = value;
        let refused = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        assert_eq!(refused["error"]["code"], "invalid_argument", "{refused}");
        let details = &refused["error"]["details"];
        assert_eq!(details["reason"], "client_required", "{refused}");
        assert_eq!(details["at"], "/args/client", "{refused}");
    }
    assert_eq!(generations(&core), 0);

    let response = owner
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    assert_account(ok(&response), &mixed.codex);
    assert_model(&mixed.launches.recv_timeout(BOUND).unwrap(), SOL);

    mixed.codex.reading(&core, 100, now() + HOUR);
    args["role"] = json!({"key":"other","title":"other"});
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_account(ok(&response), &mixed.claude.first);
    assert_model(&last_launch(&core), SONNET);
}

/// Event: every account of the chosen client is used up or on hold, and Codex has room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chosen_client_without_an_account_that_can_start_is_refused_with_the_time() {
    for held in [false, true] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let mixed = Mixed::new(&core, &mut owner).await;
        let until = now() + HOUR;
        let accounts = [&mixed.claude.first, &mixed.claude.second];
        for account in accounts {
            if held {
                write_hold(&store(&core), &account.id, until);
            } else {
                account.reading(&core, 100, until);
            }
        }
        let chosen = json!({"client_chosen":true});
        let details = mixed.refused(&core, &mut owner, chosen, CLAUDE).await;
        assert_eq!(details["retry_at"], timestamp(until), "{details}");
        let reason = if held {
            "account_held"
        } else {
            "vendor_limit_reached"
        };
        let candidates = details["candidates"].as_array().unwrap();
        for account in accounts {
            let row = (candidates.iter()).find(|row| row["account_id"] == account.id);
            let reasons = row.unwrap()["reasons"].as_array().unwrap();
            assert!(reasons.contains(&json!(reason)), "{details}");
        }

        // The preview says the same, and names no account of another client.
        let mut picker = directory_test_picker(&core).await;
        let asked = json!({"project_id":mixed.claude.project, "target":"new_agent",
            "client":CLAUDE});
        let shown = picker.req("account.plan.preview", asked).await;
        assert!(ok(&shown)["next"].is_null(), "{shown}");
        assert_eq!(ok(&shown)["reason"], candidates[0]["reasons"][0], "{shown}");
        assert_eq!(ok(&shown)["retry_at"], timestamp(until), "{shown}");
    }
}

/// Event: the plan has no account of the chosen client, or its table has no model of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chosen_client_that_the_plan_cannot_run_is_the_reason_of_the_refusal() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let mixed = Mixed::new(&core, &mut owner).await;
    let project = &mixed.claude.project;
    plan(&core, project, &[(&mixed.codex, None)], &[], true);
    let chosen = json!({"client_chosen":true});
    let details = mixed
        .refused(&core, &mut owner, chosen.clone(), CLAUDE)
        .await;
    assert_unweighed(&details, CLAUDE, "no_account_in_plan");

    mixed.codex_first(&core);
    policy(&core, |policy| {
        for kind in ["implementation", "critical"] {
            let table = policy["kinds"][kind].as_array_mut().unwrap();
            table.retain(|option| option["client"] != "codex");
        }
    });
    let mut codex = chosen;
    codex["client"] = json!("codex");
    let details = mixed
        .refused(&core, &mut owner, codex.clone(), "codex")
        .await;
    assert_unweighed(&details, "codex", "client_not_in_table");
    let response = owner
        .mutation("agent.start", mixed.start(codex.clone()), Uuid::now_v7())
        .await;
    let words = "The project's plan has no model for Codex. Choose a model or an account.";
    assert_eq!(response["error"]["message"], words);

    // Both ways out that the refusal names end in a start. The account offers the model at high
    // alone, and nobody names an effort.
    let by_account = json!({"client":"codex", "client_chosen":true, "account_id":mixed.codex.id,
        "role":{"key":"second", "title":"second"}});
    codex["model"] = json!(SOL);
    for advised in [codex, by_account] {
        let named = advised.get("model").is_some();
        let response = owner
            .mutation("agent.start", mixed.start(advised), Uuid::now_v7())
            .await;
        assert_account(ok(&response), &mixed.codex);
        let launch = mixed.launches.recv_timeout(BOUND).unwrap();
        if named {
            assert_model(&launch, SOL);
            let high = |arg: &String| arg == "model_reasoning_effort=\"high\"";
            assert!(launch.args.iter().any(high), "{:?}", launch.args);
        }
    }
}

/// Event: the person saved a Codex account for the role once, and then picks Claude Code for its
/// next start. The saved account waits for a start that can use it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_chosen_client_goes_before_the_saved_account_of_another() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let mixed = Mixed::new(&core, &mut owner).await;
    let chosen = mixed.start(json!({"client_chosen":true}));
    let response = owner
        .mutation("agent.start", chosen.clone(), Uuid::now_v7())
        .await;
    let started = ok(&response).clone();
    last_launch(&core);
    ok(&owner
        .mutation("agent.stop", stop(&started), Uuid::now_v7())
        .await);
    choose(&core, &started["role"]["id"], &mixed.codex);

    let response = owner.mutation("agent.start", chosen, Uuid::now_v7()).await;
    let again = ok(&response).clone();
    assert_account(&again, &mixed.claude.first);
    last_launch(&core);
    ok(&owner
        .mutation("agent.stop", stop(&again), Uuid::now_v7())
        .await);

    // A start that chooses no client goes to the saved account, as before.
    let response = owner
        .mutation("agent.start", mixed.start(json!({})), Uuid::now_v7())
        .await;
    assert_account(ok(&response), &mixed.codex);
    let launch = mixed.launches.recv_timeout(BOUND).unwrap();
    assert_eq!(
        launch.env.get(OsStr::new("CODEX_HOME")),
        Some(mixed.codex.home.as_os_str())
    );
}

/// Event: a person starts a new session of a role on Claude Code by name while Claude is used up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relaunch_on_a_named_client_is_refused_with_that_client_alone() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let mixed = Mixed::new(&core, &mut owner).await;
    let pair = &mixed.claude;
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    mixed.codex_first(&core);
    for account in [&pair.first, &pair.second] {
        account.reading(&core, 100, now() + HOUR);
    }
    let refused = role.relaunch(&mut owner, 1, json!({"client":CLAUDE})).await;
    let details = &refused["error"]["details"];
    assert_eq!(refused["error"]["code"], "no_account", "{refused}");
    assert_eq!(details["client"], CLAUDE, "{refused}");
    for candidate in details["candidates"].as_array().unwrap() {
        assert_eq!(candidate["client"], CLAUDE, "{refused}");
    }
    role.assert_untouched(&core, 1);
}

/// What the core says of Codex for an agent on Claude Code: the account a launch order names, and
/// the plan's answer for a replacement on that client.
async fn asked_for_codex(
    core: &Core,
    owner: &mut Client,
    project: &str,
    role: &Working,
) -> (Value, Value) {
    let args = json!({"client":"codex", "project_id":project});
    let resolved = owner.req("account.resolve", args).await;
    let mut picker = directory_test_picker(core).await;
    let args = json!({"project_id":project, "role_id":role.started["role"]["id"],
        "session":"new", "client":"codex"});
    let shown = picker.req("account.plan.preview", args).await;
    (resolved, ok(&shown).clone())
}

/// Event: a person replaces an agent of Claude Code by Codex, whose first account in the plan is
/// used up and whose second one has room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replacement_takes_the_plans_second_account_while_the_launch_order_is_refused() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let mixed = Mixed::new(&core, &mut owner).await;
    let (pair, codex) = (&mixed.claude, &mixed.codex);
    let spare = Account::register(&core, &mut owner, "codex-2", AccountClient::Codex, false).await;
    spare.catalogue(&[SOL]);
    spare.reading(&core, 20, now() + HOUR);
    plan(&core, &pair.project, &[(&pair.first, None)], &[], false);
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    let accounts = [(&pair.first, None), (codex, None), (&spare, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    codex.reading(&core, 100, now() + HOUR);

    let (resolved, shown) = asked_for_codex(&core, &mut owner, &pair.project, &role).await;
    let error = &resolved["error"];
    assert_eq!(error["code"], "account_unusable", "{resolved}");
    assert_eq!(error["details"]["account_id"], codex.id, "{resolved}");
    assert_eq!(
        error["details"]["reason"], "vendor_limit_reached",
        "{resolved}"
    );
    assert_eq!(shown["next"]["account_id"], spare.id, "{shown}");

    let press = json!({"client":"codex", "expect_account_id":spare.id});
    let response = role.relaunch(&mut owner, 1, press).await;
    assert_account(ok(&response), &spare);
    assert_model(&mixed.launches.recv_timeout(BOUND).unwrap(), SOL);
}

/// Event: the same, and the plan has Codex only among the accounts it takes last. None of them is
/// the client's default.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replacement_takes_an_overflow_account_of_a_client_without_a_default() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let mixed = Mixed::new(&core, &mut owner).await;
    let (pair, codex) = (&mixed.claude, &mixed.codex);
    let accounts = [(&pair.first, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let role = Working::start(&core, &mut owner, &pair.project, None, &pair.first).await;
    plan(&core, &pair.project, &accounts, &[codex], false);
    let update = "UPDATE accounts SET is_default = 0 WHERE client = 'codex'";
    assert_eq!(core.db().execute(update, []).unwrap(), 1);

    let (resolved, shown) = asked_for_codex(&core, &mut owner, &pair.project, &role).await;
    let error = &resolved["error"];
    assert_eq!(error["code"], "no_account", "{resolved}");
    assert_eq!(error["details"]["reason"], "no_default", "{resolved}");
    assert_eq!(shown["next"]["account_id"], codex.id, "{shown}");

    let press = json!({"client":"codex", "expect_account_id":codex.id});
    let response = role.relaunch(&mut owner, 1, press).await;
    assert_account(ok(&response), codex);
    assert_model(&mixed.launches.recv_timeout(BOUND).unwrap(), SOL);
}
