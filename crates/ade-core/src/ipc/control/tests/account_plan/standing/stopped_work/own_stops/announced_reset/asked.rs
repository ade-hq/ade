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

/// Event: an account of another client, on every system, in a folder that holds an organisation's
/// settings for Claude Code or none. Nobody asks Claude Code about such an account, so what stands
/// in that question's way does not count: with unknown limits the start is refused, by its name and
/// by the plan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_of_another_client_with_unknown_limits_is_refused() {
    for settings in [true, false] {
        eprintln!("ran: body of a codex account of unknown limits, settings {settings}");
        let core = Core::start(FakeContainment::Cgroup);
        let launches = fake_codex(&core);
        let mut owner = core.owner().await;
        let account =
            Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
        account.catalogue(&["gpt-6.2-sol"]);
        of_an_organisation(&account, settings);
        fs::write(account.home.join(TELLS_NO_LIMITS), "").unwrap();
        silent(&core, &account);
        let project = core.project("codex-unknown");
        plan(&core, &project, &[(&account, None)], &[], false);
        let mut args = json!({"project_id": project, "role": {"key": "named", "title": "named"},
            "client": "codex", "account_id": account.id, "cwd": {"kind": "project"},
            "control": {"set": "worker"}});
        let refused = owner
            .mutation("agent.start", args.clone(), Uuid::now_v7())
            .await;
        assert_eq!(refused["error"]["code"], "account_unusable", "{refused}");
        let details = &refused["error"]["details"];
        assert_eq!(details["reason"], "vendor_limit_unknown", "{refused}");
        args["role"] = json!({"key": "by-plan", "title": "by-plan"});
        args.as_object_mut().unwrap().remove("account_id");
        let refused = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        assert_eq!(refused["error"]["code"], "no_account", "{refused}");
        assert_first_account_reason(&refused, &account, "vendor_limit_unknown");
        assert!(launches.try_recv().is_err());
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
        assert!(
            details["confirm_full_limit"]["read_at"].is_string(),
            "{refused}"
        );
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
        // By the plan it is the same, and the form shows that account before the press.
        let new = json!({"project_id": pair.project, "target": "new_agent"});
        let mut picker = directory_test_picker(&core).await;
        let preview = picker.req("account.plan.preview", new).await;
        let next = &ok(&preview)["next"];
        assert_eq!(next["account_id"], pair.first.id, "{preview}");
        let started = start(&mut owner, &pair.project, "by-plan-after-reset").await;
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
        assert_eq!(summary[0]["state"], "waiting_limit", "{summary}");
        assert_eq!(summary[0]["resets_at"], Value::Null, "{summary}");
        let features: Vec<_> = FEATURES
            .iter()
            .copied()
            .chain(["restore_limit_unknown"])
            .collect();
        let (mut page, _) = core.hello(core.owner_pid, None, &features).await;
        let status = page.req("core.status", json!({})).await;
        let summary = &ok(&status)["restore_summary"];
        assert_eq!(summary[0]["state"], "limit_unknown", "{summary}");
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
        // The core stops the idle worker for the queued task, and the end of its generation takes
        // the idle mark with it, so the case waits for what becomes of the task.
        report_idle(&mut peer, &terminal, &launch).await;
        let id = ok(&queued)["queued_dispatch"]["op_id"].as_str().unwrap();
        let entry = || -> (String, Option<String>) {
            let row = "SELECT state, error FROM task_dispatch_queue WHERE op_id = ?1";
            core.db()
                .query_row(row, [id], |row| Ok((row.get(0)?, row.get(1)?)))
                .unwrap()
        };
        let (_, error) = wait("the queued task to say why it waits", || {
            Some(entry()).filter(|(state, error)| state == "queued" && error.is_some())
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

/// A worker in a terminal on the first account, idle, after which nobody can ask either account and
/// nothing is known of them.
async fn worker_of_two_silent(settings: bool) -> (Core, Client, Pair, Value) {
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
    (core, owner, pair, started)
}

/// What the form for replacing the agent of this role shows.
async fn replace_form(core: &Core, pair: &Pair, role: &Value) -> Value {
    let args = json!({"project_id": pair.project, "role_id": role, "session": "new"});
    let mut picker = directory_test_picker(core).await;
    let preview = picker.req("account.plan.preview", args).await;
    ok(&preview).clone()
}

/// A person's press on that form, by the plan unless `extra` names an account.
fn replace(role: &Value, confirm: bool, extra: Value) -> Value {
    let mut args = json!({"role_id": role, "expect_generation": 1, "session": "new", "wait_ms": 0,
        "handover": {"note": "skip", "confirm": confirm}});
    let extra = extra.as_object().unwrap().clone();
    args.as_object_mut().unwrap().extend(extra);
    args
}

/// Event: a person hands an agent over to an account that they name, of which nothing is known and
/// which cannot be asked: they asked for that start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_that_names_the_account_is_asked_for() {
    for &settings in ways() {
        let (core, mut owner, pair, started) = worker_of_two_silent(settings).await;
        let named = json!({"account_id": pair.second.id});
        let press = replace(&started["role"]["id"], false, named);
        let handed = owner
            .mutation("agent.relaunch", press, Uuid::now_v7())
            .await;
        assert_eq!(handed["ok"], true, "{handed}");
        assert_home(&last_launch(&core), &pair.second);
    }
}

/// Event: a person replaces an agent by the plan. The form shows what the press does: the same
/// refusal while a share of both accounts cannot be checked, and the same account once one can.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replacement_by_the_plan_does_what_its_form_shows() {
    for &settings in ways() {
        let (core, mut owner, pair, started) = worker_of_two_silent(settings).await;
        let role = started["role"]["id"].clone();
        let both = [(&pair.first, Some(50)), (&pair.second, Some(50))];
        plan(&core, &pair.project, &both, &[], false);
        let shown = replace_form(&core, &pair, &role).await;
        assert_eq!(shown["next"], Value::Null, "{shown}");
        assert_eq!(shown["reason"], "share_unknown", "{shown}");
        let press = replace(&role, false, json!({"by_plan": true}));
        let refused = owner
            .mutation("agent.relaunch", press.clone(), Uuid::now_v7())
            .await;
        let why = passed_by(&refused, &pair.first);
        assert!(why.contains(&shown["reason"]), "{refused}");
        assert_no_launch(&core);

        let first_only = [(&pair.first, Some(50)), (&pair.second, None)];
        plan(&core, &pair.project, &first_only, &[], false);
        let shown = replace_form(&core, &pair, &role).await;
        assert_eq!(shown["next"]["account_id"], pair.second.id, "{shown}");
        let handed = owner
            .mutation("agent.relaunch", press, Uuid::now_v7())
            .await;
        assert_eq!(handed["ok"], true, "{handed}");
        assert_home(&last_launch(&core), &pair.second);
    }
}

/// A person's agent in the dialogue on the first account, at work on its first turn, with nothing
/// stored of either account. What is then sent is what the client says of its limits, and that
/// refuses the turn.
async fn at_work_in_dialogue(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    dialogue: &Dialogue,
    settings: bool,
) -> (Role, mpsc::Sender<Value>) {
    let (refuse, refusals) = mpsc::channel();
    *dialogue.refusals.lock().unwrap() = Some(refusals);
    let args = json!({
        "project_id": pair.project, "client": "claude_code", "managed": true,
        "role": {"key": "dev", "title": "dev"}, "cwd": {"kind": "project"},
        "control": {"set": "worker"},
    });
    let response = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    let started = ok(&response).clone();
    let launch = dialogue.launch();
    assert_home(&launch, &pair.first);
    let terminal = started["terminal"].clone();
    let peer = verified_claude(core, &terminal, &launch, false).await;
    let mut role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    for account in [&pair.first, &pair.second] {
        of_an_organisation(account, settings);
        silent(core, account);
    }
    let turn = json!({"kind": "submit", "id": "8d3f2f1e-4c5b-4a6d-9e7f-0a1b2c3d4e5f",
        "text": "Fix the build"});
    let turn = json!({"terminal_id": role.terminal["id"], "expect_generation": 1,
        "action": turn});
    ok(&owner.req("dialogue.turn", turn).await);
    wait("the message", || (dialogue.told() == 1).then_some(())).await;
    let prompt = json!({"prompt_id": "turn", "prompt": "Fix the build"});
    role.reports("UserPromptSubmit", prompt).await;
    wait("the turn", || (role.state(core) == "running").then_some(())).await;
    (role, refuse)
}

/// The client says this of its limits, and the turn ends there.
async fn refused_with(
    dialogue: &Dialogue,
    role: &mut Role,
    refuse: mpsc::Sender<Value>,
    info: Value,
) {
    refuse.send(info).unwrap();
    let cut = json!({"prompt_id": "turn", "error": "rate_limit"});
    role.reports("StopFailure", cut).await;
    *dialogue.refusals.lock().unwrap() = None;
}

/// The refusal at a window of the account, which resets then.
fn refusal_at(window: &str, reset: i64) -> Value {
    let seconds = reset / 1_000;
    let mut windows = json!({});
    windows[window] = json!({"status": "rejected", "resetsAt": seconds});
    json!({"status": "rejected", "rateLimitType": window, "resetsAt": seconds,
        "isUsingOverage": false, "unifiedWindows": windows})
}

/// What is stored of the account's limits.
fn reading_of(core: &Core, account: &Account) -> Value {
    let sql = "SELECT reading FROM account_readings WHERE account_id = ?1";
    let row = core
        .db()
        .query_row(sql, [&account.id], |row| row.get::<_, String>(0));
    row.ok()
        .map_or(Value::Null, |text| serde_json::from_str(&text).unwrap())
}

/// The stored window of this name.
fn window_of(reading: &Value, name: &str) -> Value {
    let windows = reading["windows"].as_array();
    let found = windows.and_then(|all| all.iter().find(|one| one["name"] == name));
    found.cloned().unwrap_or_default()
}

/// Event: an agent in the dialogue meets its limit on an account that cannot be asked, and a person
/// replaces it by the plan and confirms after reading the pack. The limit that the dialogue told is
/// the account's reading, so neither the form, the press nor the confirmation takes that account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replacement_after_a_limit_in_the_dialogue_leaves_that_account() {
    for &settings in ways() {
        let core = looks_often("");
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let Some(dialogue) = Dialogue::install(&core).await else {
            return;
        };
        let accounts = [(&pair.first, None), (&pair.second, None)];
        plan(&core, &pair.project, &accounts, &[], false);
        pack_git(&core, true);
        let (mut role, refuse) =
            at_work_in_dialogue(&core, &mut owner, &pair, &dialogue, settings).await;
        // Another agent on the same account, at work too.
        let (other, its_launch) = core
            .launch(&mut owner, &pair.project, &pair.first.id, "other", "worker")
            .await;
        let beside = other["terminal"].clone();
        let mut its_peer = verified_claude(&core, &beside, &its_launch, false).await;
        let prompt = json!({"hook_event_name": "UserPromptSubmit", "prompt": "Fix the tests",
            "session_id": its_launch.session});
        hook(&mut its_peer, &beside, "UserPromptSubmit", prompt).await;
        wait("the other turn", || {
            (adapter(&core, &beside)?["binding"]["state"] == "running").then_some(())
        })
        .await;
        let reset = now() / 1_000 * 1_000 + 60 * MINUTE;
        refused_with(&dialogue, &mut role, refuse, refusal_at("five_hour", reset)).await;
        wait("the limit on the account", || {
            (reading_of(&core, &pair.first) != Value::Null).then_some(())
        })
        .await;
        let reading = reading_of(&core, &pair.first);
        assert_eq!(reading["source"], "claude_statusline", "{reading}");
        let window = window_of(&reading, "five_hour");
        assert_eq!(window["resets_at"], timestamp(reset), "{reading}");
        assert_eq!(window["used_percent"], 100, "{reading}");
        assert_eq!(window["reached"], true, "{reading}");
        // The other agent ends its turn, and the full window stops it there.
        check_gates(&core, &pair.project);
        assert_eq!(
            adapter(&core, &beside).unwrap()["binding"]["state"],
            "running"
        );
        let end = json!({"hook_event_name": "Stop", "session_id": its_launch.session});
        hook(&mut its_peer, &beside, "Stop", end).await;
        report_idle(&mut its_peer, &beside, &its_launch).await;
        // The agent that stands at that limit stays as it is: the reading does not stop it, also
        // once the tab says that it is idle, which a stop at a gate waits for.
        idle(&core, &mut role.peer, &role.terminal, &role.launch).await;
        check_gates(&core, &pair.project);
        stopped(&core, &beside).await;
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert_eq!(role.state(&core), "at_limit");

        let shown = replace_form(&core, &pair, &role.id).await;
        assert_eq!(shown["next"]["account_id"], pair.second.id, "{shown}");
        let press = replace(&role.id, true, json!({"by_plan": true}));
        let pressed = owner
            .mutation("agent.relaunch", press, Uuid::now_v7())
            .await;
        let handover = &ok(&pressed)["handover"];
        assert_eq!(handover["to"]["account_id"], pair.second.id, "{pressed}");
        assert_eq!(handover["phase"], "confirming", "{pressed}");
        let confirm = json!({"role_id": role.id, "handover_id": handover["id"],
            "action": "start", "pack_sha256": handover["pack_sha256"]});
        // The answer may wait for the session.
        let confirming = tokio::spawn(async move {
            let id = Uuid::now_v7();
            owner.mutation("agent.handover_confirm", confirm, id).await
        });
        let next = dialogue.launch();
        assert_home(&next, &pair.second);
        let current = json!({"id": role.terminal["id"], "generation": 2});
        let _proof = verified_claude(&core, &current, &next, false).await;
        let response = confirming.await.unwrap();
        assert_eq!(response["ok"], true, "{response}");
    }
}

/// Event: the vendor resets the account early, and the agent whose dialogue told the limit goes on
/// with the person's next message. Nobody can ask that account, so its reading still says that it
/// is full. The agent is not stopped by what it told itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_goes_on_before_the_announced_reset_is_not_stopped_by_its_own_limit() {
    for &settings in ways() {
        let core = looks_often("");
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let Some(dialogue) = Dialogue::install(&core).await else {
            return;
        };
        let accounts = [(&pair.first, None), (&pair.second, None)];
        plan(&core, &pair.project, &accounts, &[], false);
        let (mut role, refuse) =
            at_work_in_dialogue(&core, &mut owner, &pair, &dialogue, settings).await;
        let reset = now() / 1_000 * 1_000 + 60 * MINUTE;
        refused_with(&dialogue, &mut role, refuse, refusal_at("five_hour", reset)).await;
        wait("the limit on the account", || {
            (reading_of(&core, &pair.first) != Value::Null).then_some(())
        })
        .await;
        let next = json!({"prompt_id": "next", "prompt": "Go on"});
        role.reports("UserPromptSubmit", next).await;
        let stop = json!({"prompt_id": "next", "background_tasks": []});
        role.reports("Stop", stop).await;
        wait("the end of the next turn", || {
            (role.state(&core) == "waiting_input").then_some(())
        })
        .await;
        idle(&core, &mut role.peer, &role.terminal, &role.launch).await;
        check_gates(&core, &pair.project);
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert_eq!(role.state(&core), "waiting_input");
        let window = window_of(&reading_of(&core, &pair.first), "five_hour");
        assert_eq!(window["resets_at"], timestamp(reset));
    }
}

/// Event: the dialogue tells the limit of one window while the other window's stored end has passed.
/// Once the told reset has passed too, a ceiling is judged on both, and a person's start goes
/// through.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_window_that_ended_stays_in_the_reading_that_a_dialogue_tells() {
    const DAY: i64 = 24 * 60 * MINUTE;
    for &settings in ways() {
        for (ended, told) in [("seven_day", "five_hour"), ("five_hour", "seven_day")] {
            let core = looks_often("");
            let mut owner = core.owner().await;
            let pair = Pair::claude(&core, &mut owner, false).await;
            let Some(dialogue) = Dialogue::install(&core).await else {
                return;
            };
            let accounts = [(&pair.first, None), (&pair.second, None)];
            plan(&core, &pair.project, &accounts, &[], false);
            let (mut role, refuse) =
                at_work_in_dialogue(&core, &mut owner, &pair, &dialogue, settings).await;
            let ahead = if told == "five_hour" {
                60 * MINUTE
            } else {
                3 * DAY
            };
            let reset = now() / 1_000 * 1_000 + ahead;
            let past = now() / 1_000 * 1_000 - MINUTE;
            // What a session told an hour ago.
            let before = json!({"source": "claude_statusline",
                "read_at": timestamp(now() - 60 * MINUTE), "verdict": "room",
                "windows": [window_told(ended, 70, past), window_told(told, 20, reset)]});
            under_lock(&core, || store_reading(&core, &pair.first, &before));
            refused_with(&dialogue, &mut role, refuse, refusal_at(told, reset)).await;
            wait("the limit on the account", || {
                (window_of(&reading_of(&core, &pair.first), told)["reached"] == true).then_some(())
            })
            .await;
            let reading = reading_of(&core, &pair.first);
            assert_eq!(
                window_of(&reading, ended)["resets_at"],
                timestamp(past),
                "{reading}"
            );
            // The told reset passes: the stored time is moved instead of waiting.
            let mut later = reading.clone();
            for one in later["windows"].as_array_mut().unwrap() {
                if one["name"] == told {
                    one["resets_at"] = json!(timestamp(past));
                }
            }
            under_lock(&core, || store_reading(&core, &pair.first, &later));
            // A ceiling and not a share: the use of this dialogue's agent cannot be read, and a
            // share of a window that it overlaps says unknown (accounts.md 4.4).
            let bound = "UPDATE accounts SET limit_ceiling_percent = 50 WHERE id = ?1";
            under_lock(&core, || {
                core.db().execute(bound, [&pair.first.id]).unwrap()
            });
            let started = named(&mut owner, &pair.project, "after", &pair.first).await;
            assert_account(ok(&started), &pair.first);
            assert_home(&last_launch(&core), &pair.first);
        }
    }
}

/// A window as a status line leaves it in the store.
fn window_told(name: &str, used: u8, end: i64) -> Value {
    let minutes = if name == "five_hour" { 300 } else { 10_080 };
    json!({"name": name, "used_percent": used, "resets_at": timestamp(end),
        "window_minutes": minutes, "reached": false})
}

/// Puts this reading in place of what is stored of the account.
fn store_reading(core: &Core, account: &Account, reading: &Value) {
    let at = crate::wire::accounts::parse_limit_timestamp(reading["read_at"].as_str().unwrap());
    core.db()
        .execute(
            "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(account_id) DO UPDATE SET reading=excluded.reading, read_at=excluded.read_at",
            params![account.id, reading.to_string(), at],
        )
        .unwrap();
}

/// Event: the dialogue tells the limit of one model, or a limit without a time. Neither is stored of
/// the account, and a person's start there goes through.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_of_one_model_or_without_a_time_told_in_the_dialogue_leaves_the_account_open() {
    for &settings in ways() {
        for model in [false, true] {
            let core = looks_often("");
            let mut owner = core.owner().await;
            let pair = Pair::claude(&core, &mut owner, false).await;
            let Some(dialogue) = Dialogue::install(&core).await else {
                return;
            };
            let accounts = [(&pair.first, None), (&pair.second, None)];
            plan(&core, &pair.project, &accounts, &[], false);
            let (mut role, refuse) =
                at_work_in_dialogue(&core, &mut owner, &pair, &dialogue, settings).await;
            let info = if model {
                let seconds = now() / 1_000 + 3_600;
                json!({"status": "rejected", "rateLimitType": "seven_day_opus",
                    "resetsAt": seconds, "isUsingOverage": false})
            } else {
                json!({"status": "rejected", "rateLimitType": "five_hour", "isUsingOverage": false,
                    "unifiedWindows": {"five_hour": {"status": "rejected"}}})
            };
            refused_with(&dialogue, &mut role, refuse, info).await;
            wait("the limit", || {
                (role.state(&core) == "at_limit").then_some(())
            })
            .await;
            two_looks(&core).await;
            assert_eq!(reading_of(&core, &pair.first), Value::Null);
            let started = named(&mut owner, &pair.project, "next", &pair.first).await;
            assert_account(ok(&started), &pair.first);
            assert_home(&last_launch(&core), &pair.first);
        }
    }
}

/// Event: a role starts agents by its command on accounts that cannot be asked and of which nothing
/// is known, naming one and by the plan. A role asked for those starts too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_role_that_starts_an_agent_by_its_command_needs_no_reading_either() {
    for &settings in ways() {
        let (core, mut owner, pair) = two_silent(settings).await;
        let (seated, lead_launch) = core
            .launch(&mut owner, &pair.project, &pair.second.id, "lead", "lead")
            .await;
        let _lead = Lead::of(&core, &pair.project, &seated, &lead_launch).await;
        let (mut hand, _) = core.capability(&lead_launch).await;
        for (key, named) in [("named", Some(&pair.second)), ("by-plan", None)] {
            let mut args = json!({"project_id": pair.project, "role": {"key": key, "title": key},
                "client": "claude_code", "cwd": {"kind": "project"},
                "control": {"set": "worker"}});
            if let Some(account) = named {
                args["account_id"] = json!(account.id);
            }
            let started = hand.mutation("agent.start", args, Uuid::now_v7()).await;
            let account = named.unwrap_or(&pair.first);
            assert_account(ok(&started), account);
            assert_home(&last_launch(&core), account);
        }
    }
}

/// Event: an account is named for a start and for a replacement: first with no bound there, then
/// with a share of it that cannot be checked. What the form reads of that account is what the press
/// meets.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_that_names_an_account_meets_what_the_form_read_of_it() {
    for &settings in ways() {
        for share in [None, Some(50)] {
            let (core, mut owner, pair, started) = worker_of_two_silent(settings).await;
            let role = started["role"]["id"].clone();
            let accounts = [(&pair.first, None), (&pair.second, share)];
            plan(&core, &pair.project, &accounts, &[], false);
            let resolve = json!({"client": "claude_code", "account_id": pair.second.id,
                "project_id": pair.project});
            let mut picker = directory_test_picker(&core).await;
            let read = picker.req("account.resolve", resolve).await;
            let press = replace(&role, false, json!({"account_id": pair.second.id}));
            let pressed = owner
                .mutation("agent.relaunch", press, Uuid::now_v7())
                .await;
            if share.is_some() {
                for refused in [&read, &pressed] {
                    let details = &refused["error"]["details"];
                    assert_eq!(details["reason"], "share_unknown", "{refused}");
                    assert_eq!(details["unaskable"], true, "{refused}");
                }
                assert_no_launch(&core);
            } else {
                assert_eq!(read["ok"], true, "{read}");
                assert_eq!(pressed["ok"], true, "{pressed}");
                assert_home(&last_launch(&core), &pair.second);
            }
        }
    }
}

/// Event: an agent in a terminal stands at its limit on an account that cannot be asked, and no
/// reading of the account says so. A replacement by the plan leaves that account, in the form and
/// at the press; a press that names it goes through.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_replacement_by_the_plan_leaves_the_account_that_the_agent_stands_at() {
    for &settings in ways() {
        for named in [false, true] {
            let (core, mut owner, pair) = two_silent(settings).await;
            pack_git(&core, true);
            let mut role = Role::limited(&core, &mut owner, &pair, "worker").await;
            let window = json!({"used_percentage": 100, "resets_at": far_reset() / 1000});
            let payload = json!({"session_id": role.launch.session,
                "rate_limits": {"five_hour": window}});
            let line = json!({"t": "ntf", "op": "adapter.report", "args": {
                "terminal_id": role.terminal["id"], "generation": role.terminal["generation"],
                "source": "claude_statusline", "event": null, "payload": payload,
                "truncated": false, "payload_bytes": payload.to_string().len(),
            }});
            role.peer.send(&line).await;
            wait("the full window", || {
                let limit = adapter(&core, &role.terminal)?["binding"]["limit"]["kind"].clone();
                (limit == "usage_limit").then_some(())
            })
            .await;
            let count = "SELECT COUNT(*) FROM account_readings WHERE account_id = ?1";
            let readings: i64 = core
                .db()
                .query_row(count, [&pair.first.id], |row| row.get(0))
                .unwrap();
            assert_eq!(readings, 0);
            let (next, extra) = if named {
                (&pair.first, json!({"account_id": pair.first.id}))
            } else {
                let shown = replace_form(&core, &pair, &role.id).await;
                assert_eq!(shown["next"]["account_id"], pair.second.id, "{shown}");
                (&pair.second, json!({"by_plan": true}))
            };
            let press = replace(&role.id, false, extra);
            let handed = owner
                .mutation("agent.relaunch", press, Uuid::now_v7())
                .await;
            assert_eq!(handed["ok"], true, "{handed}");
            assert_home(&last_launch(&core), next);
        }
    }
}

/// Event: a move by itself has to replace the agent, because the other account holds another history
/// of its session. It does not take an account of which nothing is known; with a reading of it the
/// same move replaces the agent there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_automatic_replacement_looks_as_strictly_as_before() {
    for &settings in ways() {
        for read in [false, true] {
            let core = looks_often("");
            let mut owner = core.owner().await;
            let pair = Pair::claude(&core, &mut owner, false).await;
            let worker = Worker::idle(&core, &mut owner, &pair).await;
            of_an_organisation(&pair.second, settings);
            pack_git(&core, true);
            let session = format!("projects/team-fixture/{}.jsonl", worker.launch.session);
            let held = pair.second.home.join(session);
            fs::create_dir_all(held.parent().unwrap()).unwrap();
            fs::write(held, b"another history\n").unwrap();
            silent(&core, &pair.second);
            under_lock(&core, || {
                pair.first.reading(&core, 60, far_reset());
                if read {
                    pair.second.reading(&core, 10, far_reset());
                }
            });
            let share = [(&pair.first, Some(50)), (&pair.second, None)];
            plan(&core, &pair.project, &share, &[], true);
            check_gates(&core, &pair.project);
            if read {
                let next = last_launch(&core);
                assert_home(&next, &pair.second);
                assert!(!next.args.iter().any(|arg| arg == "--resume"));
            } else {
                stopped(&core, &worker.terminal).await;
                two_looks(&core).await;
                assert_no_launch(&core);
                let count = "SELECT COUNT(*) FROM role_handovers";
                let handovers: i64 = core.db().query_row(count, [], |row| row.get(0)).unwrap();
                assert_eq!(handovers, 0);
            }
        }
    }
}

/// Event: the client says that its limit is met and names no time. That says nothing of the account,
/// and a person's start there goes through.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_told_without_a_time_leaves_the_account_open() {
    for &settings in ways() {
        let (core, mut owner, pair) = two_silent(settings).await;
        let _met = Role::limited(&core, &mut owner, &pair, "worker").await;
        two_looks(&core).await;
        let count = "SELECT COUNT(*) FROM account_readings WHERE account_id = ?1";
        let readings: i64 = core
            .db()
            .query_row(count, [&pair.first.id], |row| row.get(0))
            .unwrap();
        assert_eq!(readings, 0);
        let started = named(&mut owner, &pair.project, "next", &pair.first).await;
        assert_account(ok(&started), &pair.first);
        assert_home(&last_launch(&core), &pair.first);
    }
}

/// Event: the numbers of an account were read hours ago and both windows still run. Where nobody can
/// ask for newer ones they count, under a share and under a ceiling of a project with a plan; where
/// the account can be asked they say nothing until it is.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_was_last_known_counts_at_any_age_only_where_nobody_can_ask() {
    for &settings in ways() {
        for askable in [false, true] {
            let (core, mut owner, pair) = two_silent(settings).await;
            if askable {
                if settings {
                    fs::remove_file(pair.first.home.join("remote-settings.json")).unwrap();
                }
                can_be_asked(&pair.first);
            }
            let reading = json!({"source": "claude_statusline",
                "read_at": timestamp(now() - 240 * MINUTE), "verdict": "room",
                "windows": [window_told("five_hour", 20, now() + 30 * MINUTE),
                    window_told("seven_day", 40, now() + 3 * 24 * 60 * MINUTE)]});
            under_lock(&core, || store_reading(&core, &pair.first, &reading));
            let share = [(&pair.first, Some(50)), (&pair.second, None)];
            plan(&core, &pair.project, &share, &[], false);
            let started = named(&mut owner, &pair.project, "share", &pair.first).await;
            if askable {
                let details = &started["error"]["details"];
                assert_eq!(details["reason"], "vendor_limit_unknown", "{started}");
                assert_no_launch(&core);
                continue;
            }
            assert_account(ok(&started), &pair.first);
            assert_home(&last_launch(&core), &pair.first);
            // The five-hour share is under its number now: reached, and not unknown.
            let share = [(&pair.first, Some(10)), (&pair.second, None)];
            plan(&core, &pair.project, &share, &[], false);
            share_reached(&core, &mut owner, &pair, "over-five-hours").await;
            // A share of the week, over and under the week's number.
            weekly_share(&core, &pair.project, &pair.first, 50);
            let started = named(&mut owner, &pair.project, "week", &pair.first).await;
            assert_account(ok(&started), &pair.first);
            assert_home(&last_launch(&core), &pair.first);
            weekly_share(&core, &pair.project, &pair.first, 30);
            share_reached(&core, &mut owner, &pair, "over-week").await;
            let bound = "UPDATE accounts SET limit_ceiling_percent = 50 WHERE id = ?1";
            under_lock(&core, || {
                core.db().execute(bound, [&pair.first.id]).unwrap()
            });
            weekly_share(&core, &pair.project, &pair.first, 50);
            let started = named(&mut owner, &pair.project, "ceiling", &pair.first).await;
            assert_account(ok(&started), &pair.first);
            assert_home(&last_launch(&core), &pair.first);
            // The ceiling alone under both numbers, the share still over them: its own refusal.
            let under = "UPDATE accounts SET limit_ceiling_percent = 10 WHERE id = ?1";
            under_lock(&core, || {
                core.db().execute(under, [&pair.first.id]).unwrap()
            });
            let refused = named(&mut owner, &pair.project, "over-ceiling", &pair.first).await;
            let details = &refused["error"]["details"];
            assert_eq!(details["reason"], "ceiling_reached", "{refused}");
            assert_no_launch(&core);
        }
    }
}

/// A named start is refused for a share that is reached, and nothing is launched.
async fn share_reached(core: &Core, owner: &mut Client, pair: &Pair, key: &str) {
    let refused = named(owner, &pair.project, key, &pair.first).await;
    let details = &refused["error"]["details"];
    assert_eq!(details["reason"], "share_reached", "{refused}");
    assert_no_launch(core);
}

/// A plan whose share of the account is one of the week.
fn weekly_share(core: &Core, project: &str, account: &Account, cap: u8) {
    use crate::store::account_plan::{AccountPlan, AccountPlanEntry};
    let service = core.service();
    let handle = service.store_handle().unwrap();
    let mut db = handle.lock().unwrap();
    let revision = db.project_account_plan(project).unwrap().revision;
    let entry = crate::wire::accounts::AccountProjectEntry {
        account_id: account.id.clone(),
        client: Some(account.client),
        spend_cap: None,
    };
    let plan = AccountPlan {
        accounts: None,
        auto_move: false,
        allowed: vec![AccountPlanEntry {
            account: entry,
            limit_share_percent: Some(cap),
            five_hour_share_percent: None,
        }],
        overflow: Vec::new(),
    };
    db.replace_account_plan(project, revision, plan).unwrap();
}

/// The client of `bin/claude` for an account of a plan that it does not answer for: asked for the
/// limits or the models of that account, it names an organisation's plan, and every such question is
/// counted. Other folders are answered as recorded, and a start is told to the case.
fn of_a_plan(core: &mut Core, account: &Account) -> Arc<AtomicUsize> {
    let program = core.root.path().canonicalize().unwrap().join("bin/claude");
    let (send, launches) = mpsc::channel();
    core.launches = launches;
    let asked = Arc::new(AtomicUsize::new(0));
    let (counted, folder) = (asked.clone(), account.home.clone());
    core.machine.register_program(
        &program,
        Arc::new(move |ctx: ProcCtx, args: Vec<String>| {
            let words: Vec<_> = args.iter().map(String::as_str).collect();
            let home = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
            let home = home.map(PathBuf::from);
            if words == ["--version"] {
                ctx.write_out(b"2.1.341 (Claude Code)\n").unwrap();
            } else if matches!(
                words[..],
                ["auth", "status"] | ["--safe-mode", "auth", "status"]
            ) {
                let status = json!({"authMethod": "claude.ai", "configDirectory": home});
                ctx.write_out(status.to_string().as_bytes()).unwrap();
            } else if claude_answers::asked(&words) {
                if home.as_ref() != Some(&folder) {
                    claude_answers::answer(&ctx);
                } else if let Some(request) = claude_answers::request(&ctx) {
                    counted.fetch_add(1, Ordering::SeqCst);
                    let (mut answer, _) = claude_answers::Limits::recorded(now()).told();
                    answer["response"]["response"]["subscription_type"] = json!("enterprise");
                    answer["response"]["response"]["rate_limits"] = Value::Null;
                    claude_answers::reply(&ctx, &request, answer);
                }
            } else {
                let session = words
                    .windows(2)
                    .find(|arg| matches!(arg[0], "--session-id" | "--resume"))
                    .unwrap()[1]
                    .to_owned();
                let input_bytes = Arc::new(AtomicUsize::new(0));
                send.send(Launch {
                    pid: ctx.pid(),
                    env: ctx.environment().clone(),
                    session,
                    args,
                    input_bytes: input_bytes.clone(),
                })
                .unwrap();
                while let Ok(event) = ctx.next_event(true, BOUND) {
                    match event {
                        Event::Input(bytes) => {
                            input_bytes.fetch_add(bytes.len(), Ordering::Relaxed);
                        }
                        Event::Tick | Event::Resize(_) => {}
                        Event::Eof | Event::Signal(_) => break,
                    }
                }
            }
        }),
    );
    asked
}

/// What a question before the session left of the account: its plan is not answered for.
fn plan_refused(core: &Core, account: &Account) {
    use crate::wire::usage::UsageNoneWhy;
    let service = core.service();
    let handle = service.store_handle().unwrap();
    let mut db = handle.lock().unwrap();
    let mut row = db.account(&account.id).unwrap().unwrap();
    let why = UsageNoneWhy::ClaudePlanUnsupported;
    db.save_claude_limit_failure(&mut row, why, now()).unwrap();
}

/// adehq asks for the account's limits, as it does before a start, also beside a session.
async fn asks(core: &Core, account: &Account) {
    let (service, id) = (core.service(), account.id.clone());
    let read = tokio::task::spawn_blocking(move || service.read_limits_for_start(&id).map(drop));
    read.await.unwrap().unwrap();
}

/// The stored numbers hold the told reset of the five-hour window, and the reason that nobody asks
/// stands beside them. Windows stores no reason: the system itself says it.
fn stands_as_told(core: &Core, account: &Account, reset: i64) {
    let reading = reading_of(core, account);
    if !super::super::after_a_try::never_asked() {
        assert_eq!(reading["failure"], "claude_plan_unsupported", "{reading}");
    }
    let window = window_of(&reading, "five_hour");
    assert_eq!(window["resets_at"], timestamp(reset), "{reading}");
    assert_eq!(window["used_percent"], 100, "{reading}");
}

/// The session tells by its status line that the five-hour limit of its account is used up until
/// `reset`, and then stands at its prompt, where adehq stops it.
async fn meets_its_limit(
    core: &Core,
    peer: &mut Client,
    terminal: &Value,
    launch: &Launch,
    account: &Account,
    reset: i64,
) {
    let failure = json!({"hook_event_name": "StopFailure", "error": "rate_limit",
        "session_id": launch.session});
    hook(peer, terminal, "StopFailure", failure).await;
    wait("the rate-limit failure", || {
        (adapter(core, terminal)?["binding"]["state"] == "at_limit").then_some(())
    })
    .await;
    let window = json!({"used_percentage": 100, "resets_at": reset / 1_000});
    let payload = json!({"session_id": launch.session, "prompt_id": format!("limit-{reset}"),
        "rate_limits": {"five_hour": window}});
    let line = json!({"t": "ntf", "op": "adapter.report", "args": {
        "terminal_id": terminal["id"], "generation": terminal["generation"],
        "source": "claude_statusline", "event": null, "payload": payload,
        "truncated": false, "payload_bytes": payload.to_string().len(),
    }});
    peer.send(&line).await;
    wait("the reset on the account", || {
        let window = window_of(&reading_of(core, account), "five_hour");
        (window["resets_at"] == timestamp(reset)).then_some(())
    })
    .await;
    report_idle(peer, terminal, launch).await;
    wait("the stop at the limit", || {
        (adapter(core, terminal)?["binding"]["state"] == "ended").then_some(())
    })
    .await;
}

/// The stop's record says that the agent goes on at this time.
async fn promised(core: &Core, work: &Work, reset: i64) {
    wait("the wait for the reset", || {
        let open = "SELECT wait_due_at FROM recovery_episodes
                    WHERE closed_at IS NULL AND state = 'waiting'";
        let due = core
            .db()
            .query_row(open, [], |row| row.get::<_, Option<i64>>(0));
        (due.ok().flatten() == Some(reset)).then_some(())
    })
    .await;
    two_looks(core).await;
    let record = work.ended(core);
    assert_eq!(record["goes_on"], true, "{record}");
    assert_eq!(record["until"], json!(timestamp(reset)), "{record}");
}

/// Event: the account is of a plan that Claude Code does not answer for, and its session tells a
/// limit by the status line, and after the try another one. It stays an account that cannot be
/// asked: nobody asks about it, its numbers and the told reset stand, and each reset gets its try.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_of_the_status_line_leaves_a_plan_unasked() {
    let mut core = watching_long();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let asked = of_a_plan(&mut core, &pair.first);
    // The reading of the account's registration would hold the question back.
    silent(&core, &pair.first);
    asks(&core, &pair.first).await;
    let questions = asked.load(Ordering::SeqCst);
    assert_eq!(
        questions,
        usize::from(!super::super::after_a_try::never_asked())
    );
    let mut worker = Worker::idle(&core, &mut owner, &pair).await;
    recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
    under_lock(&core, || {
        pair.second.reading(&core, 100, now() + 300 * MINUTE);
    });
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], true);
    let reset = far_reset() / 1_000 * 1_000;
    let (terminal, launch) = (&worker.terminal, &worker.launch);
    meets_its_limit(
        &core,
        &mut worker.peer,
        terminal,
        launch,
        &pair.first,
        reset,
    )
    .await;
    promised(&core, &worker.work, reset).await;
    past_reset(&core, reset, || {}).await;
    // The start comes before any look at the stored reading: it is what a person meets.
    let tried = core.launches.recv_timeout(BOUND);
    let tried = tried.expect("a try at the first announced time");
    assert_resume(&tried, &pair.first, &worker.launch);
    assert_eq!(asked.load(Ordering::SeqCst), questions);

    let terminal = json!({"id": worker.terminal["id"], "generation": 2});
    let mut peer = verified_claude(&core, &terminal, &tried, true).await;
    let next = far_reset() / 1_000 * 1_000 + 60 * MINUTE;
    meets_its_limit(&core, &mut peer, &terminal, &tried, &pair.first, next).await;
    stands_as_told(&core, &pair.first, next);
    promised(&core, &worker.work, next).await;
    past_reset(&core, next, || {}).await;
    let again = last_launch(&core);
    assert_resume(&again, &pair.first, &worker.launch);
    two_looks(&core).await;
    assert_no_launch(&core);
    assert_eq!(asked.load(Ordering::SeqCst), questions);
}

/// Event: the same with the limit told in the dialogue. Neither the next question before a start nor
/// the list of models reaches the client, and what was told stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_told_in_the_dialogue_leaves_a_plan_unasked() {
    let mut core = looks_often("reading_min_interval_ms = 1\n");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let asked = of_a_plan(&mut core, &pair.first);
    let Some(dialogue) = Dialogue::install(&core).await else {
        return;
    };
    let accounts = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &accounts, &[], false);
    let (mut role, refuse) = at_work_in_dialogue(&core, &mut owner, &pair, &dialogue, false).await;
    plan_refused(&core, &pair.first);
    let questions = asked.load(Ordering::SeqCst);
    let reset = now() / 1_000 * 1_000 + 60 * MINUTE;
    refused_with(&dialogue, &mut role, refuse, refusal_at("five_hour", reset)).await;
    wait("the limit on the account", || {
        (window_of(&reading_of(&core, &pair.first), "five_hour")["reached"] == true).then_some(())
    })
    .await;
    stands_as_told(&core, &pair.first, reset);
    asks(&core, &pair.first).await;
    let (mut picker, _) = core
        .hello(core.owner_pid, None, &["accounts", "account_model_catalog"])
        .await;
    let args = json!({"client": "claude_code", "account_id": pair.first.id,
        "project_id": pair.project});
    ok(&picker.req("account.model_options", args).await);
    assert_eq!(asked.load(Ordering::SeqCst), questions);
    stands_as_told(&core, &pair.first, reset);
    // Signed out and in again: what was told goes with the old sign-in, and the client is asked
    // anew.
    let out = "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_out')
               WHERE id = ?1";
    under_lock(&core, || core.db().execute(out, [&pair.first.id]).unwrap());
    let account = json!({"account_id": pair.first.id});
    ok(&owner.req("account.check_sign_in", account).await);
    asks(&core, &pair.first).await;
    let reading = reading_of(&core, &pair.first);
    assert_eq!(window_of(&reading, "five_hour"), Value::Null, "{reading}");
    let asked_anew = asked.load(Ordering::SeqCst) > questions;
    assert_eq!(asked_anew, !super::super::after_a_try::never_asked());
}

/// Event: an account holds numbers with no reason beside them, as a session told them to an older
/// build, and then the client is asked and does not answer for the plan. What the session told stays,
/// with the reason; what a question gave goes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_plan_keeps_what_a_session_told_and_not_what_a_question_gave() {
    // Windows never asks.
    if super::super::after_a_try::never_asked() {
        return;
    }
    for source in ["claude_statusline", "claude_usage_control"] {
        let mut core = recovering();
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let asked = of_a_plan(&mut core, &pair.first);
        let (told, reset) = (now() - 10 * MINUTE, now() + 60 * MINUTE);
        let before = json!({"source": source, "read_at": timestamp(told), "verdict": "room",
            "windows": [window_told("five_hour", 20, reset)]});
        under_lock(&core, || store_reading(&core, &pair.first, &before));
        asks(&core, &pair.first).await;
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        let reading = reading_of(&core, &pair.first);
        assert_eq!(reading["failure"], "claude_plan_unsupported", "{reading}");
        let window = window_of(&reading, "five_hour");
        if source == "claude_statusline" {
            assert_eq!(reading["source"], source, "{reading}");
            assert_eq!(reading["read_at"], timestamp(told), "{reading}");
            assert_eq!(window["resets_at"], timestamp(reset), "{reading}");
        } else {
            assert_eq!(window, Value::Null, "{reading}");
        }
    }
}

/// Event: the account is of a plan that Claude Code does not answer for, its session has told its
/// numbers since, and then the person signs in a key outside adehq. A start that nobody pressed
/// asks who is signed in and does not go by the stored sign-in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_after_a_status_line_asks_who_is_signed_in() {
    if ade_platform::host_os() == ade_platform::HostOs::Windows {
        eprintln!(
            "ran: DID NOTHING, a_start_after_a_status_line_asks_who_is_signed_in: on Windows no \
             Claude account is asked about"
        );
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::verified(&core, &mut owner, &pair).await;
    plan_refused(&core, &pair.first);
    let service = core.service();
    let handle = service.store_handle().unwrap();
    let terminal = worker.terminal["id"].as_str().unwrap();
    let generation = worker.terminal["generation"].as_u64().unwrap();
    let window = json!({"used_percentage": 30, "resets_at": (now() + 3_600_000) / 1_000});
    let payload = json!({"rate_limits": {"five_hour": window}});
    let row = {
        let mut db = handle.lock().unwrap();
        let payload = payload.as_object().unwrap();
        let told = service.record_claude_limits(&mut db, terminal, generation, payload, now());
        assert!(told.unwrap().is_some(), "the status line was not stored");
        db.account(&pair.first.id).unwrap().unwrap()
    };
    client_says(&pair.first, "api_key");
    let cwd = pair.first.home.clone();
    let started = tokio::task::spawn_blocking(move || {
        let env = ade_platform::Environment::new();
        let billing = crate::accounts::moves::BillingCheck {
            env: &env,
            codex_openai_thread: false,
        };
        let started = service.check_new_session(&row, &cwd, billing);
        started.map_err(|refusal| refusal.details)
    })
    .await
    .unwrap();
    let asked = questions(&pair.first);
    eprintln!("ran: a start after a status line: {started:?}, asked {asked}");
    assert!(
        started.is_err(),
        "a start that nobody pressed takes a key: {started:?}"
    );
}
