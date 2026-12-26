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
        // The core stops the idle worker for the queued task, and the end of its generation takes
        // the idle mark with it, so the case waits for what becomes of the task.
        report_idle(&mut peer, &terminal, &launch).await;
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
        let peer = verified_claude(&core, &terminal, &launch, false).await;
        let mut role = Role {
            id: started["role"]["id"].clone(),
            terminal,
            launch,
            peer,
        };
        for account in [&pair.first, &pair.second] {
            of_an_organisation(account, settings);
            silent(&core, account);
        }
        let turn = json!({"kind": "submit", "id": "8d3f2f1e-4c5b-4a6d-9e7f-0a1b2c3d4e5f",
            "text": "Fix the build"});
        let turn = json!({"terminal_id": role.terminal["id"], "expect_generation": 1,
            "action": turn});
        ok(&owner.req("dialogue.turn", turn).await);
        wait("the message", || (dialogue.told() == 1).then_some(())).await;
        let prompt = json!({"prompt_id": "turn", "prompt": "Fix the build"});
        role.reports("UserPromptSubmit", prompt).await;
        wait("the turn", || {
            (role.state(&core) == "running").then_some(())
        })
        .await;
        let reset = now() / 1_000 * 1_000 + 60 * MINUTE;
        let seconds = reset / 1_000;
        let info = json!({"status": "rejected", "rateLimitType": "five_hour", "resetsAt": seconds,
            "isUsingOverage": false,
            "unifiedWindows": {"five_hour": {"status": "rejected", "resetsAt": seconds}}});
        refuse.send(info).unwrap();
        let cut = json!({"prompt_id": "turn", "error": "rate_limit"});
        role.reports("StopFailure", cut).await;
        *dialogue.refusals.lock().unwrap() = None;
        let told = || {
            let sql = "SELECT json_extract(reading, '$.windows[0].resets_at')
                       FROM account_readings WHERE account_id = ?1";
            let row = core
                .db()
                .query_row(sql, [&pair.first.id], |row| row.get::<_, Option<String>>(0));
            row.ok().flatten()
        };
        let until = wait("the limit on the account", told).await;
        assert_eq!(until, timestamp(reset));
        // The agent that stands at that limit stays as it is: the reading does not stop it, also
        // once the tab says that it is idle, which a stop at a gate waits for.
        idle(&core, &mut role.peer, &role.terminal, &role.launch).await;
        check_gates(&core, &pair.project);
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

/// account.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_task_old_wait_line() {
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
