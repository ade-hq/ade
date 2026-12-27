//! The accounts that the wizard of a new project asks before «Создать» (projects.md 2.1).
use super::{
    all_accounts::{signed_in_with, unchecked},
    *,
};
use crate::store::account_plan::AccountPlanAccounts;

/// The plan of a project whose first agent starts at once, and what it says of that agent.
async fn asked(owner: &mut Client, account: Option<&Account>) -> (Option<String>, Vec<Value>) {
    let mut pm = json!({"key":"pm", "title":"PM", "client":"claude_code", "start":"now"});
    if let Some(account) = account {
        pm["account_id"] = json!(account.id);
    }
    let args = json!({"args":{"name":"Shop", "key":"shop", "code":{"kind":"new"},
        "agent_mode":"team", "roles":[pm]}});
    let response = owner.req("project.plan", args).await;
    let plan = &ok(&response)["plan"];
    let problems = plan["problems"].as_array().unwrap().iter();
    (
        plan["roles"][0]["account_id"].as_str().map(str::to_owned),
        problems
            .filter(|problem| problem["pointer"] == "/roles/0/account_id")
            .cloned()
            .collect(),
    )
}

fn template(core: &Core, accounts: &[&Account]) {
    let handle = core.service().store_handle().unwrap();
    let mut store = handle.lock().unwrap();
    let revision = store.default_account_plan().unwrap().revision;
    let allowed = accounts.iter().map(|account| AccountPlanEntry {
        account: AccountProjectEntry {
            account_id: account.id.clone(),
            client: Some(account.client),
            spend_cap: None,
        },
        limit_share_percent: None,
        five_hour_share_percent: None,
    });
    let plan = AccountPlan {
        auto_move: true,
        allowed: allowed.collect(),
        ..AccountPlan::default()
    };
    store
        .set_default_account_plan(revision, Some(plan))
        .unwrap();
}

/// Event: a person has a paid key as the default of Claude Code and a subscription beside it, and
/// makes a project. It works on all subscriptions, and the key is none of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paid_default_is_never_the_first_agents_account_beside_all_subscriptions() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let claude = AccountClient::ClaudeCode;
    let key = Account::register(&core, &mut owner, "key", claude, true).await;
    ok(&owner
        .req("account.set_default", json!({"account_id":key.id}))
        .await);
    // Without a subscription the project gets no list, and the key serves it as before.
    assert_eq!(
        asked(&mut owner, None).await,
        (Some(key.id.clone()), vec![])
    );

    // A subscription of another program makes the list, and Claude Code has no account in it.
    let codex = Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
    codex.catalogue(&["gpt-6.2-sol"]);
    let (account, problems) = asked(&mut owner, None).await;
    assert_eq!(account, None, "{problems:?}");
    assert_eq!(problems[0]["code"], "no_account", "{problems:?}");
    assert_eq!(problems[0]["details"]["client"], "claude_code");
    assert_eq!(problems[0]["details"]["retry_at"], Value::Null);

    // Nobody has answered about extra charges for the only one, so it goes as the start does.
    let open = unchecked(&core, &mut owner, "open").await;
    assert_eq!(asked(&mut owner, None).await, (Some(open.id), vec![]));

    let checked = Account::register(&core, &mut owner, "checked", claude, false).await;
    checked.reading(&core, 20, now() + 3_600_000);
    assert_eq!(asked(&mut owner, None).await, (Some(checked.id), vec![]));

    // The person may still name the key for this one agent.
    let named = asked(&mut owner, Some(&key)).await;
    assert_eq!(named, (Some(key.id), vec![]));
}

/// Event: the default account is not among the accounts for new projects.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_agent_goes_to_an_account_of_the_template() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let claude = AccountClient::ClaudeCode;
    let main = Account::register(&core, &mut owner, "main", claude, false).await;
    main.reading(&core, 20, now() + 3_600_000);
    // Nobody has read its limits yet. The plan asks no vendor, and the launch reads them.
    let listed = Account::register(&core, &mut owner, "listed", claude, false).await;
    template(&core, &[&listed]);
    assert_eq!(asked(&mut owner, None).await, (Some(listed.id), vec![]));
}

/// Event: the only account of the template has been removed, or its limit has run out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_template_without_a_free_account_is_said_before_the_project_is_made() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let claude = AccountClient::ClaudeCode;
    let main = Account::register(&core, &mut owner, "main", claude, false).await;
    main.reading(&core, 20, now() + 3_600_000);
    let full = Account::register(&core, &mut owner, "full", claude, false).await;
    let reset = now() + 3_600_000;
    full.reading(&core, 100, reset);
    template(&core, &[&full]);
    let (account, problems) = asked(&mut owner, None).await;
    assert_eq!(account, None, "{problems:?}");
    assert_eq!(problems[0]["code"], "no_account", "{problems:?}");
    let until = problems[0]["details"]["retry_at"].as_str().unwrap();
    assert!(until >= timestamp(reset).as_str(), "{until}");

    let removed = owner
        .mutation(
            "account.remove",
            json!({"account_id":full.id}),
            Uuid::now_v7(),
        )
        .await;
    ok(&removed);
    let (account, problems) = asked(&mut owner, None).await;
    assert_eq!(account, None, "{problems:?}");
    assert_eq!(problems[0]["code"], "no_account", "{problems:?}");
    assert_eq!(problems[0]["details"]["retry_at"], Value::Null);

    let named = asked(&mut owner, Some(&main)).await;
    assert_eq!(named, (Some(main.id), vec![]));
}

/// The list of a new project is the template's own rule when it names one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_template_of_all_accounts_gives_the_first_agent_a_subscription() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let claude = AccountClient::ClaudeCode;
    let key = Account::register(&core, &mut owner, "key", claude, true).await;
    let default = json!({"account_id":key.id});
    ok(&owner.req("account.set_default", default).await);
    let checked = Account::register(&core, &mut owner, "checked", claude, false).await;
    checked.reading(&core, 20, now() + 3_600_000);
    {
        let handle = core.service().store_handle().unwrap();
        let mut store = handle.lock().unwrap();
        let plan = AccountPlan {
            accounts: Some(AccountPlanAccounts::All),
            ..AccountPlan::default()
        };
        store.set_default_account_plan(0, Some(plan)).unwrap();
    }
    assert_eq!(asked(&mut owner, None).await, (Some(checked.id), vec![]));
}

/// Event: the only subscription has used up its limit, or can charge extra. Nobody has checked it,
/// and the wizard says so before the project is made, as it does of a list.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unchecked_account_that_cannot_start_the_first_agent_is_said_before_the_project_is_made()
{
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let only = unchecked(&core, &mut owner, "only").await;
    let reset = now() + 3_600_000;
    only.reading(&core, 100, reset);
    let (account, problems) = asked(&mut owner, None).await;
    assert_eq!(account, None, "{problems:?}");
    assert_eq!(problems[0]["code"], "no_account", "{problems:?}");
    let details = &problems[0]["details"];
    assert_eq!(details["retry_at"], timestamp(reset), "{problems:?}");
    let named = &details["candidates"][0];
    assert_eq!(named["account_id"], only.id, "{problems:?}");
    assert_eq!(named["reasons"], json!(["vendor_limit_reached"]));

    only.reading(&core, 20, reset);
    let paid = json!({"account_id":only.id, "overage":"possible"});
    ok(&owner.req("account.update", paid).await);
    let (account, problems) = asked(&mut owner, None).await;
    assert_eq!(account, None, "{problems:?}");
    assert_eq!(problems[0]["code"], "no_account", "{problems:?}");
    assert_eq!(problems[0]["details"]["retry_at"], Value::Null);

    // The person may still name it for this one agent.
    let named = asked(&mut owner, Some(&only)).await;
    assert_eq!(named, (Some(only.id), vec![]));
}

/// Event: the only subscription is signed in with a token, and nobody has said whether it can charge
/// extra. The wizard names it before the project is made, and the person chooses it there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_first_agent_goes_to_a_token_only_when_the_person_names_it() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let only = unchecked(&core, &mut owner, "only").await;
    signed_in_with(&core, &mut owner, &only, Some("oauth_token")).await;
    let (account, problems) = asked(&mut owner, None).await;
    assert_eq!(account, None, "a token without its name: {problems:?}");
    assert_eq!(problems[0]["code"], "no_account", "{problems:?}");
    let details = &problems[0]["details"];
    assert_eq!(details["by_hand"], only.id, "{problems:?}");
    let named = &details["candidates"][0];
    assert_eq!(named["account_id"], only.id, "{problems:?}");
    assert_eq!(named["reasons"][0], "metered", "{problems:?}");

    let named = asked(&mut owner, Some(&only)).await;
    assert_eq!(named, (Some(only.id.clone()), vec![]));

    // One that nobody has answered for is taken beside it, also once the token charges nothing and
    // stands first.
    let open = unchecked(&core, &mut owner, "open").await;
    for overage in ["unknown", "none"] {
        let answer = json!({"account_id":only.id, "overage":overage});
        ok(&owner.req("account.update", answer).await);
        let beside = asked(&mut owner, None).await;
        assert_eq!(beside, (Some(open.id.clone()), vec![]), "{overage}");
    }
}
