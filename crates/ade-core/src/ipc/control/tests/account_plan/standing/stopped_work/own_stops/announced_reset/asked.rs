//! A start that somebody asked for, on an account whose limits cannot be asked
//! (docs/contracts/accounts.md 4.4), and what adehq does by itself, which looks as strictly as
//! before.
use super::*;
use crate::{
    tasks::independence::Pool,
    wire::{
        common::{AuthScheme, Principal, PrincipalKind},
        tasks::{TaskRef, TaskSameMakerPoolItemReason, TaskVendor},
    },
};

/// Nothing is stored of the account's limits.
fn silent(core: &Core, account: &Account) {
    let forget = "DELETE FROM account_readings WHERE account_id = ?1";
    under_lock(core, || core.db().execute(forget, [&account.id]).unwrap());
}

/// A project with a plan on two accounts that cannot be asked and of which nothing is known.
async fn two_silent(settings: bool) -> (Core, Client, Pair) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    for account in [&pair.first, &pair.second] {
        of_an_organisation(account, settings);
        silent(&core, account);
    }
    (core, owner, pair)
}

/// A person's start of a new agent on the account they name.
async fn named(owner: &mut Client, project: &str, key: &str, account: &Account) -> Value {
    let args = json!({"project_id": project, "role": {"key": key, "title": key},
        "client": "claude_code", "account_id": account.id, "cwd": {"kind": "project"},
        "control": {"set": "worker"}});
    owner.mutation("agent.start", args, Uuid::now_v7()).await
}

/// Why the plan's refusal passed this account by.
#[track_caller]
fn passed_by(response: &Value, account: &Account) -> Vec<Value> {
    assert_eq!(response["error"]["code"], "no_account", "{response}");
    let candidates = response["error"]["details"]["candidates"].as_array();
    let of_it = candidates
        .unwrap()
        .iter()
        .find(|one| one["account_id"] == account.id);
    of_it.unwrap()["reasons"].as_array().unwrap().clone()
}

/// Event: a person starts an agent on an account that cannot be asked and of which nothing is known,
/// by its name and by the plan. The window shows the plan's account before the press.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_somebody_asked_for_needs_no_reading_of_an_account_that_cannot_be_asked() {
    for &settings in ways() {
        let (core, mut owner, pair) = two_silent(settings).await;
        let started = named(&mut owner, &pair.project, "named", &pair.second).await;
        assert_account(ok(&started), &pair.second);
        assert_home(&last_launch(&core), &pair.second);
        let new = json!({"project_id": pair.project, "target": "new_agent"});
        let mut picker = directory_test_picker(&core).await;
        let preview = picker.req("account.plan.preview", new).await;
        assert_eq!(
            ok(&preview)["next"]["account_id"],
            pair.first.id,
            "{preview}"
        );
        let started = start(&mut owner, &pair.project, "by-plan").await;
        assert_account(ok(&started), &pair.first);
        assert_home(&last_launch(&core), &pair.first);
    }
}

/// Event: by the plan, an account with known room comes first, also where it stands later in the
/// plan. When it is full, the one that cannot be asked takes the start, and not once a window of
/// that one is known as used up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn by_the_plan_known_room_comes_first_and_a_window_known_as_used_up_holds() {
    for &settings in ways() {
        let (core, mut owner, pair) = two_silent(settings).await;
        // The second account can be asked, and has room.
        let remote = pair.second.home.join("remote-settings.json");
        if settings {
            fs::remove_file(remote).unwrap();
        }
        can_be_asked(&pair.second);
        under_lock(&core, || pair.second.reading(&core, 20, far_reset()));
        let started = start(&mut owner, &pair.project, "known-room").await;
        assert_account(ok(&started), &pair.second);
        assert_home(&last_launch(&core), &pair.second);
        under_lock(&core, || pair.second.reading(&core, 100, far_reset()));
        let started = start(&mut owner, &pair.project, "nobody-can-ask").await;
        assert_account(ok(&started), &pair.first);
        assert_home(&last_launch(&core), &pair.first);
        under_lock(&core, || pair.first.reading(&core, 100, far_reset()));
        let refused = start(&mut owner, &pair.project, "used-up").await;
        let why = passed_by(&refused, &pair.first);
        assert!(why.contains(&json!("vendor_limit_reached")), "{refused}");
        let refused = named(&mut owner, &pair.project, "used-up-named", &pair.first).await;
        let details = &refused["error"]["details"];
        assert_eq!(details["reason"], "vendor_limit_reached", "{refused}");
        assert_no_launch(&core);
    }
}

/// Event: the project has a share of an account that cannot be asked. While nothing is known of it
/// the start is refused for the share, and says what the person can do. Past an announced reset the
/// share is judged on the record as it stands after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_share_holds_while_it_cannot_be_checked_and_not_past_the_announced_reset() {
    for &settings in ways() {
        let (core, mut owner, pair) = two_silent(settings).await;
        let share = [(&pair.first, Some(50))];
        plan(&core, &pair.project, &share, &[], false);
        let refused = named(&mut owner, &pair.project, "unknown", &pair.first).await;
        let details = &refused["error"]["details"];
        assert_eq!(details["reason"], "share_unknown", "{refused}");
        assert_eq!(details["unaskable"], true, "{refused}");
        assert_eq!(details["limit_percent"], 50, "{refused}");
        let refused = start(&mut owner, &pair.project, "unknown-by-plan").await;
        let why = passed_by(&refused, &pair.first);
        assert!(why.contains(&json!("share_unknown")), "{refused}");
        assert!(!why.contains(&json!("vendor_limit_unknown")), "{refused}");
        assert_no_launch(&core);
        let (read, reset) = (now() - 360 * MINUTE, now() - MINUTE);
        under_lock(&core, || pair.first.reading_at(&core, 90, reset, read));
        let started = named(&mut owner, &pair.project, "after-reset", &pair.first).await;
        assert_account(ok(&started), &pair.first);
        assert_home(&last_launch(&core), &pair.first);
    }
}

/// Event: a ceiling on an account that cannot be asked, and an account that can be asked and did not
/// answer. The first refusal says what the person can do; the second is as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ceiling_that_cannot_be_checked_says_so_and_an_askable_account_is_refused_as_before() {
    for &settings in ways() {
        let (core, mut owner, pair) = two_silent(settings).await;
        let bound = "UPDATE accounts SET limit_ceiling_percent = 50 WHERE id = ?1";
        under_lock(&core, || {
            core.db().execute(bound, [&pair.first.id]).unwrap()
        });
        let refused = named(&mut owner, &pair.project, "ceiling", &pair.first).await;
        let details = &refused["error"]["details"];
        assert_eq!(details["reason"], "ceiling_unknown", "{refused}");
        assert_eq!(details["unaskable"], true, "{refused}");
        if settings {
            fs::remove_file(pair.second.home.join("remote-settings.json")).unwrap();
        }
        can_be_asked(&pair.second);
        let refused = named(&mut owner, &pair.project, "askable", &pair.second).await;
        let details = &refused["error"]["details"];
        assert_eq!(details["reason"], "vendor_limit_unknown", "{refused}");
        assert_eq!(details["unaskable"], Value::Null, "{refused}");
        assert_no_launch(&core);
    }
}

/// Event: the window is closed with an agent on such an account, of which nothing is known any more,
/// and opened again. Nobody asked for that start: it looks as strictly as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_restore_of_the_window_looks_as_strictly_as_before() {
    for &settings in ways() {
        let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let (started, launch) = core
            .launch(
                &mut owner,
                &pair.project,
                &pair.first.id,
                "worker",
                "worker",
            )
            .await;
        let terminal = started["terminal"].clone();
        let mut peer = verified_claude(&core, &terminal, &launch, false).await;
        idle(&core, &mut peer, &terminal, &launch).await;
        of_an_organisation(&pair.first, settings);
        silent(&core, &pair.first);
        let close = owner
            .mutation("core.prepare_window_close", json!({}), Uuid::now_v7())
            .await;
        assert_eq!(ok(&close)["failures"], json!([]), "{close}");
        core.restart();
        let mut owner = core.owner().await;
        let status = owner.req("core.status", json!({})).await;
        let summary = &ok(&status)["restore_summary"];
        assert_eq!(summary[0]["state"], "unavailable", "{summary}");
        assert_no_launch(&core);
    }
}

/// Event: a worker's next task waits until its turn ends, and by then nothing is known of its
/// account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_task_looks_as_strictly_as_before() {
    for &settings in ways() {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let (_, seat) = core
            .launch(&mut owner, &pair.project, &pair.second.id, "lead", "lead")
            .await;
        let (mut lead, _) = core.capability(&seat).await;
        let (started, launch) = core
            .launch(
                &mut owner,
                &pair.project,
                &pair.first.id,
                "worker",
                "worker",
            )
            .await;
        let terminal = started["terminal"].clone();
        let mut peer = verified_claude(&core, &terminal, &launch, false).await;
        let (mut worker, _) = core.capability(&launch).await;
        let task = json!({"project_id": pair.project, "kind": "research", "title": "Count"});
        let created = lead.mutation("task.create", task, Uuid::now_v7()).await;
        let task = ok(&created)["task"]["id"].clone();
        let gives = json!({"task_id": task, "purpose": "work",
            "to": {"kind": "role", "role_id": started["role"]["id"]}});
        ok(&lead
            .mutation("task.dispatch", gives.clone(), Uuid::now_v7())
            .await);
        let hand_in = json!({"task_id": task, "result": "ready", "summary": "Ready",
            "report": "Two rows"});
        ok(&worker
            .mutation("task.return", hand_in, Uuid::now_v7())
            .await);
        let queued = lead.mutation("task.dispatch", gives, Uuid::now_v7()).await;
        assert_eq!(
            ok(&queued)["queued_dispatch"]["state"],
            "queued",
            "{queued}"
        );
        of_an_organisation(&pair.first, settings);
        silent(&core, &pair.first);
        let stop = json!({"hook_event_name": "Stop", "session_id": launch.session});
        hook(&mut peer, &terminal, "Stop", stop).await;
        idle(&core, &mut peer, &terminal, &launch).await;
        let entry = || -> (String, Option<String>) {
            let row = "SELECT state, error FROM task_dispatch_queue";
            core.db()
                .query_row(row, [], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
        };
        let (_, error) = wait("the end of the queued task", || {
            Some(entry()).filter(|(state, _)| state == "refused")
        })
        .await;
        assert!(
            error.as_deref().unwrap().contains("vendor_limit_unknown"),
            "{error:?}"
        );
        assert_no_launch(&core);
    }
}

/// Event: a review looks for an account of another maker. That look is no start that somebody asked
/// for, unlike the person's look at what a start on the same account would do.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_pool_of_independent_reviewers_looks_as_strictly_as_before() {
    for &settings in ways() {
        let (core, mut owner, pair) = two_silent(settings).await;
        let task = json!({"project_id": pair.project, "kind": "research", "title": "Count"});
        let created = owner.mutation("task.create", task, Uuid::now_v7()).await;
        let task_id = ok(&created)["task"]["id"].as_str().unwrap().to_owned();
        let asked = json!({"client": "claude_code", "account_id": pair.first.id,
            "project_id": pair.project});
        let resolved = owner.req("account.resolve", asked).await;
        assert_eq!(resolved["ok"], true, "{resolved}");
        let service = core.service();
        let task = {
            let handle = service.store_handle().unwrap();
            let store = handle.lock().unwrap();
            let reference = TaskRef::Id {
                task_id: task_id.as_str().into(),
            };
            store.task(&reference).unwrap().unwrap()
        };
        let principal = Principal {
            kind: PrincipalKind::Owner,
            via: AuthScheme::Peer,
            role_id: None,
            project_id: None,
            generation: None,
            device_id: None,
            set: None,
            session: None,
        };
        let Ok(pool) = Pool::read(&service, &principal, &task, &[TaskVendor::Openai]) else {
            panic!("the pool was not read");
        };
        for account in [&pair.first, &pair.second] {
            let left_out = pool.excluded().iter().any(|item| {
                item.account_id == account.id
                    && item.reason == TaskSameMakerPoolItemReason::VendorLimitUnknown
            });
            assert!(left_out, "{:?}", pool.excluded());
        }
    }
}

/// Event: a person hands an agent over to another account, of which nothing is known and which
/// cannot be asked. By the plan the press is refused and the agent goes on running; with the account
/// named they asked for that start, and it goes through.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_that_names_the_account_is_asked_for_and_one_by_the_plan_is_not() {
    for &settings in ways() {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let (started, launch) = core
            .launch(
                &mut owner,
                &pair.project,
                &pair.first.id,
                "worker",
                "worker",
            )
            .await;
        let terminal = started["terminal"].clone();
        let mut peer = verified_claude(&core, &terminal, &launch, false).await;
        idle(&core, &mut peer, &terminal, &launch).await;
        for account in [&pair.first, &pair.second] {
            of_an_organisation(account, settings);
            silent(&core, account);
        }
        pack_git(&core, true);
        let by_plan = json!({"role_id": started["role"]["id"], "expect_generation": 1,
            "session": "new", "by_plan": true, "wait_ms": 0,
            "handover": {"note": "skip", "confirm": false}});
        let shown = json!({"project_id": pair.project, "role_id": started["role"]["id"],
            "session": "new"});
        let mut picker = directory_test_picker(&core).await;
        let preview = picker.req("account.plan.preview", shown).await;
        eprintln!("835H preview {preview}");
        let refused = owner
            .mutation("agent.relaunch", by_plan, Uuid::now_v7())
            .await;
        eprintln!("835H by plan {refused}");
        eprintln!("835H first {} second {}", pair.first.id, pair.second.id);
        assert_eq!(refused["ok"], false, "{refused}");
        let why = refused["error"].to_string();
        assert!(why.contains("vendor_limit_unknown"), "{refused}");
        assert_no_launch(&core);
        let named = json!({"role_id": started["role"]["id"], "expect_generation": 1,
            "session": "new", "account_id": pair.second.id, "wait_ms": 0,
            "handover": {"note": "skip", "confirm": false}});
        let handed = owner
            .mutation("agent.relaunch", named, Uuid::now_v7())
            .await;
        assert_eq!(handed["ok"], true, "{handed}");
        assert_home(&last_launch(&core), &pair.second);
    }
}
