//! What whoever gave out the work hears when its worker stands after a limit, has no account left,
//! or is brought back by recovery (docs/contracts/tasks.md 2.4 and 3.1).
use super::*;
use crate::ipc::control::tests::stop_reasons::{Lead, Mortal, Work, millis};

mod no_account;
mod orderly_stop;
mod own_stops;

/// The lead has its own account, so that the worker's limit is not its own.
async fn lead(core: &Core, owner: &mut Client, pair: &Pair, seat: &str) -> Lead {
    let (started, launch) = core
        .launch(owner, &pair.project, &pair.second.id, seat, seat)
        .await;
    Lead::of(core, &pair.project, &started, &launch).await
}

/// What the assignment says now, with the time at which the core wrote it.
fn recorded(core: &Core, work: &Work) -> (Value, i64) {
    let ended = work.ended(core);
    let at = millis(&ended["at"]);
    (ended, at)
}

/// The person's notice takes its time and its promise from here (accounts.md 4.4): they are those of
/// the record.
#[track_caller]
fn person_hears_the_same(core: &Core, terminal: &Value, record: &Value) {
    let none_free = record["reason"] == "no_account";
    let id = terminal["id"].as_str().unwrap();
    let store = store(core);
    let after =
        crate::tasks::ended::after_stop(&core.service(), &store.lock().unwrap(), id, none_free);
    let after = after.unwrap();
    assert_eq!(after.no_account, none_free, "{record}");
    assert_eq!(after.goes_on, record["goes_on"] == true, "{record}");
    assert_eq!(json!(after.until), record["until"], "{record}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_stands_after_its_reset_or_after_its_restart_is_told_each_time_once() {
    if !has_a_probe() {
        return;
    }
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 1000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let (core, _vendor, mut owner, pair) = with_pair(core).await;
    let mut lead = lead(&core, &mut owner, &pair, "lead").await;
    let (started, launch) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let work = lead.gives(&started).await;
    let role = Role::reaches_its_limit(&core, &started, launch).await;
    let reset = now() - 30 * MINUTE;
    has_room_after(&core, &pair, &role, reset).await;
    let shown = waits_for(&mut owner, &pair, &role, "limit_reset").await;
    wait("the notice", || (work.told(&core).len() == 1).then_some(())).await;
    two_looks(&core).await;
    let (first, at) = recorded(&core, &work);
    let expected = json!({"reason": "limit_reset", "evidence": "adapter_state",
        "at": timestamp(at), "wait": shown["id"]});
    let what = "Its limit has reset, but it did not go on.";
    let notice = work.notice("worker", what, reset, None, at);
    work.told_once(&core, &expected, &notice);

    let (mut role, _line) = pressed(&core, &mut owner, role, &shown).await;
    role.peer = verified_claude(&core, &role.terminal, &role.launch, true).await;
    let shown = waits_for(&mut owner, &pair, &role, "resumed_idle").await;
    wait("its notice", || (work.told(&core).len() == 2).then_some(())).await;
    two_looks(&core).await;
    let (second, at) = recorded(&core, &work);
    let expected = json!({"reason": "resumed_idle", "evidence": "adapter_state",
        "at": timestamp(at), "wait": shown["id"]});
    assert_eq!(second, expected);
    assert_eq!(work.rows(&core), [first, second]);
    let told = work.told(&core);
    assert_eq!(told.len(), 2, "{told:?}");
    let what = "Its session was resumed, but it did not go on.";
    let notice = work.notice("worker", what, millis(&shown["since"]), None, at);
    assert_eq!(told[1].1, notice);
}

/// The other account is on hold, and the hold says until when.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_only_other_account_is_on_hold_is_told_with_the_end_of_the_hold() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut lead = lead(&core, &mut owner, &pair, "lead").await;
    let (started, launch) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let work = lead.gives(&started).await;
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    idle(&core, &mut peer, terminal, &launch).await;
    let held = hold(&core, &pair.project, &pair.second).await;
    pair.first.reading(&core, 100, now() + 60 * MINUTE);
    check_gates(&core, &pair.project);
    wait("the notice", || {
        (!work.told(&core).is_empty()).then_some(())
    })
    .await;
    two_looks(&core).await;
    let (ended, at) = recorded(&core, &work);
    let expected = json!({"reason": "no_account", "evidence": "adapter_state",
        "at": timestamp(at), "wait": ended["wait"], "until": held["until"]});
    let until = millis(&held["until"]);
    let notice = work.notice("worker", "No account is free.", at, Some(until), at);
    work.told_once(&core, &expected, &notice);
}

/// Two ways lead to such a stop, and both are over before the core could look at the tab again.
/// This one: the agent stands at its own limit, and no account can take it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_the_core_stops_with_every_account_used_up_is_told_before_it_is_gone() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut lead = lead(&core, &mut owner, &pair, "lead").await;
    let (started, launch) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let work = lead.gives(&started).await;
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    let session = &launch.session;
    let cut = json!({"hook_event_name": "StopFailure", "error": "rate_limit",
        "session_id": session});
    hook(&mut peer, terminal, "StopFailure", cut).await;
    let reset = now() / 1000 + 3600;
    let shown = json!({"session_id": session, "prompt_id": "fixture-limit",
        "rate_limits": {"five_hour": {"used_percentage": 100, "resets_at": reset}}});
    peer.send(&json!({"t": "ntf", "op": "adapter.report", "args": {
        "terminal_id": terminal["id"], "generation": terminal["generation"],
        "source": "claude_statusline", "event": null, "payload": shown,
        "truncated": false, "payload_bytes": shown.to_string().len()
    }}))
    .await;
    wait("the limit", || {
        (adapter(&core, terminal)?["binding"]["limit"]["kind"] == "usage_limit").then_some(())
    })
    .await;
    wait("the account's own reading of it", || {
        let reading = "SELECT max(json_extract(value, '$.used_percent'))
                       FROM account_readings, json_each(reading, '$.windows') WHERE account_id = ?1";
        let used: Option<f64> = core
            .db()
            .query_row(reading, [&pair.first.id], |row| row.get(0))
            .unwrap();
        used.is_some_and(|used| used >= 100.0).then_some(())
    })
    .await;
    pair.second.reading(&core, 100, reset * 1000);
    // A full reading of its own account would stop it the other way, in the next case.
    pair.first.reading(&core, 20, reset * 1000);
    // The stop can follow at once and ends the confirmed idle with the generation.
    report_idle(&mut peer, terminal, &launch).await;
    wait("the notice", || {
        (!work.told(&core).is_empty()).then_some(())
    })
    .await;
    stopped(&core, terminal).await;
    two_looks(&core).await;
    let (ended, at) = recorded(&core, &work);
    assert!(ended["wait"].is_string(), "{ended}");
    let expected = json!({"reason": "no_account", "evidence": "adapter_state",
        "at": timestamp(at), "wait": ended["wait"]});
    work.told_once(
        &core,
        &expected,
        &work.notice("worker", USED_UP, at, None, at),
    );
}

/// The other way: the reading of the agent's account is full, so the plan stops the agent as it
/// stands, and then finds no account for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_the_plan_stops_at_a_full_account_is_told_when_no_other_has_room() {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut lead = lead(&core, &mut owner, &pair, "lead").await;
    let (started, launch) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let work = lead.gives(&started).await;
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    idle(&core, &mut peer, terminal, &launch).await;
    for account in [&pair.second, &pair.first] {
        account.reading(&core, 100, now() + 60 * MINUTE);
    }
    check_gates(&core, &pair.project);
    stopped(&core, terminal).await;
    wait("the notice", || {
        (!work.told(&core).is_empty()).then_some(())
    })
    .await;
    two_looks(&core).await;
    let (_, at) = recorded(&core, &work);
    let expected = json!({"reason": "no_account", "evidence": "adapter_state",
        "at": timestamp(at)});
    work.told_once(
        &core,
        &expected,
        &work.notice("worker", USED_UP, at, None, at),
    );
}

const USED_UP: &str = "Its limit is used up and no other account has room.";

/// The first generation of this tab has ended.
async fn stopped(core: &Core, terminal: &Value) {
    wait("the stop by the core", || {
        let ended = "SELECT end_reason FROM generations WHERE terminal_id = ?1 AND n = 1";
        let terminal = [terminal["id"].as_str()];
        core.db()
            .query_row(ended, terminal, |row| row.get::<_, Option<String>>(0))
            .unwrap()
    })
    .await;
}

const RECOVERY: &str = "recovery_confirm_ms = 5000\nrecovery_watch_ms = 300\n\
                        recovery_retry_ms = 10\nrecovery_tick_ms = 50\n";

/// A team whose workers end when they are told to, and whose recovery brings them back.
async fn mortal_team() -> (Core, Arc<Mortal>, Client, Pair) {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        RECOVERY,
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mortal = Mortal::install(&mut core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    (core, mortal, owner, pair)
}

/// A worker with this task ends with an error, and recovery may bring it back.
async fn crashes(
    core: &Core,
    owner: &mut Client,
    pair: &Pair,
    lead: &mut Lead,
    key: &str,
) -> (Role, Work) {
    let (started, launch) = core
        .launch(owner, &pair.project, &pair.first.id, key, "worker")
        .await;
    let work = lead.gives(&started).await;
    let terminal = started["terminal"].clone();
    let peer = verified_claude(core, &terminal, &launch, false).await;
    let role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    allow(owner, &role, "ade", &["crash"], 0).await;
    let service = core.service();
    service
        .pty
        .test_type(role.terminal["id"].as_str().unwrap(), b"exit\r");
    wait("the notice", || (!work.told(core).is_empty()).then_some(())).await;
    (role, work)
}

/// The one notice of the end says that adehq starts the agent again.
fn told_that_it_goes_on(core: &Core, work: &Work, key: &str) {
    let rows = work.rows(core);
    assert_eq!(rows.len(), 1, "{rows:?}");
    let at = millis(&rows[0]["at"]);
    let expected = json!({"reason": "exited", "evidence": "process_exit", "at": timestamp(at),
        "goes_on": true});
    assert_eq!(rows[0], expected);
    let told = work.told(core);
    assert_eq!(told.len(), 1, "{told:?}");
    let what = "Its process ended. adehq will start it again.";
    assert_eq!(told[0].1, work.notice(key, what, at, None, at));
}

/// Who heard that this role was not brought back.
fn failures(core: &Core, title: &str) -> Vec<String> {
    let db = core.db();
    let mut rows = db
        .prepare(
            "SELECT r.key FROM messages m JOIN roles r ON r.id = m.to_role_id
             WHERE m.kind = 'notice' AND json_extract(m.notice, '$.event') = 'recovery_failed'
                 AND m.text LIKE ?1 || ' was not recovered after a crash:%' ORDER BY r.key",
        )
        .unwrap();
    rows.query_map([title], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worker_that_recovery_brings_back_is_told_once_as_one_that_goes_on() {
    let (core, _mortal, mut owner, pair) = mortal_team().await;
    let mut lead = lead(&core, &mut owner, &pair, "lead").await;
    let (role, work) = crashes(&core, &mut owner, &pair, &mut lead, "worker").await;
    told_that_it_goes_on(&core, &work, "worker");

    let launch = last_launch(&core);
    assert_eq!(launch.session, role.launch.session);
    let mut terminal = role.terminal.clone();
    terminal["generation"] = json!(2);
    let mut peer = verified_claude(&core, &terminal, &launch, true).await;
    let prompt = json!({"hook_event_name": "UserPromptSubmit", "prompt": "Go on",
        "session_id": launch.session});
    hook(&mut peer, &terminal, "UserPromptSubmit", prompt).await;
    wait("the end of the recovery", || {
        let closed = "SELECT count(*) FROM recovery_episodes WHERE closed_at IS NOT NULL";
        let closed: i64 = core.db().query_row(closed, [], |row| row.get(0)).unwrap();
        (closed == 1).then_some(())
    })
    .await;
    wait("the work to go on", || {
        work.ended(&core).is_null().then_some(())
    })
    .await;
    told_that_it_goes_on(&core, &work, "worker");
    assert!(failures(&core, "worker").is_empty());
}

/// Event: a worker on a server of the person's own ends. Recovery never brings such a role back,
/// so the notice of its end promises nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_worker_on_a_persons_server_is_told_as_one_that_stays() {
    let (core, _mortal, mut owner, pair) = mortal_team().await;
    let mut lead = lead(&core, &mut owner, &pair, "lead").await;
    let (started, launch) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let work = lead.gives(&started).await;
    let terminal = started["terminal"].clone();
    let peer = verified_claude(&core, &terminal, &launch, false).await;
    let role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    allow(&mut owner, &role, "ade", &["crash"], 0).await;
    let local = json!({"address":"http://127.0.0.1:1/v1", "model":"work"});
    let kept = "UPDATE roles SET local = ?1 WHERE id = ?2";
    core.db()
        .execute(kept, params![local.to_string(), role.id.as_str()])
        .unwrap();
    let service = core.service();
    service
        .pty
        .test_type(role.terminal["id"].as_str().unwrap(), b"exit\r");
    wait("the notice", || {
        (!work.told(&core).is_empty()).then_some(())
    })
    .await;

    let rows = work.rows(&core);
    assert_eq!(rows.len(), 1, "{rows:?}");
    let at = millis(&rows[0]["at"]);
    let what = "Its process ended and the task is not handed in.";
    let told = work.told(&core);
    assert_eq!(told[0].1, work.notice("worker", what, at, None, at));
    let episodes = "SELECT count(*) FROM recovery_episodes";
    let episodes: i64 = core.db().query_row(episodes, [], |row| row.get(0)).unwrap();
    assert_eq!(episodes, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_recovery_is_told_once_to_whoever_gave_out_the_work_and_once_to_the_pm() {
    let (core, mortal, mut owner, pair) = mortal_team().await;
    mortal.stays_down.store(true, Ordering::Release);
    let mut pm = lead(&core, &mut owner, &pair, "pm").await;
    let mut lead = lead(&core, &mut owner, &pair, "lead").await;
    for (key, given_out_by, told) in [
        ("first", &mut lead, &["lead", "pm"][..]),
        ("second", &mut pm, &["pm"][..]),
    ] {
        let (role, work) = crashes(&core, &mut owner, &pair, given_out_by, key).await;
        wait("the end of the recovery", || {
            (!failures(&core, key).is_empty()).then_some(())
        })
        .await;
        assert_eq!(failures(&core, key), told, "{key}");
        // Nobody is told twice of one stop, and nothing says any more that the agent goes on.
        told_that_it_goes_on(&core, &work, key);
        let (ended, at) = recorded(&core, &work);
        let expected = json!({"reason": "exited", "evidence": "process_exit", "at": timestamp(at)});
        assert_eq!(ended, expected, "{key}");
        for _ in 0..3 {
            assert_eq!(last_launch(&core).session, role.launch.session, "{key}");
        }
        assert_no_launch(&core);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_agent_program_names_it_to_the_owner_pm_and_dispatcher() {
    for (language, reason) in [
        ("en", "Claude Code was not found on the computer"),
        ("ru", "Claude Code не найден на компьютере"),
    ] {
        let (core, _mortal, mut owner, pair) = mortal_team().await;
        let service = core.service();
        let state = &service.platform.paths.dirs().state;
        fs::write(state.join("ui-settings.json"), json!({"language": language}).to_string()).unwrap();
        service.notifications.test_capture(&service);
        let _pm = lead(&core, &mut owner, &pair, "pm").await;
        let mut dispatcher = lead(&core, &mut owner, &pair, "lead").await;
        let (started, launch) = core
            .launch(&mut owner, &pair.project, &pair.first.id, "worker", "worker")
            .await;
        let _work = dispatcher.gives(&started).await;
        let terminal = started["terminal"].clone();
        let peer = verified_claude(&core, &terminal, &launch, false).await;
        let role = Role {
            id: started["role"]["id"].clone(),
            terminal,
            launch,
            peer,
        };
        allow(&mut owner, &role, "ade", &["crash"], 0).await;
        plan(&core, &pair.project, &[(&pair.first, None), (&pair.second, None)], &[], false);
        let program = core.root.path().canonicalize().unwrap().join("bin/claude");
        core.machine.move_program(&program, program.with_extension("aside"));
        service.pty.test_type(role.terminal["id"].as_str().unwrap(), b"exit\r");

        let (notice_title, notice) = wait("the desktop recovery notice", || {
            service.notifications.test_shown_with_titles().into_iter().find(|(_, text)| {
                text.starts_with("Not recovered") || text.starts_with("Не восстановлен")
            })
        }).await;
        assert!(notice.contains(reason) && !notice.contains('{'), "{language}: {notice}");
        let listed = owner.req("role.list", json!({"project_id": pair.project})).await;
        let view = ok(&listed)["roles"].as_array().unwrap().iter()
            .find(|candidate| candidate["id"] == role.id).unwrap();
        let recovery = &view["recovery"];
        assert_eq!(recovery["last"]["outcome"], "failed", "{view}");
        assert_eq!(recovery["last"]["reason"], "client_not_installed", "{view}");
        assert_eq!(view["client"], "claude_code", "{view}");

        let db = core.db();
        let mut query = db.prepare(
            "SELECT roles.key, messages.text FROM messages JOIN roles ON roles.id = messages.to_role_id
             WHERE messages.kind = 'notice' AND json_extract(messages.notice, '$.event') = 'recovery_failed'
             ORDER BY roles.key",
        ).unwrap();
        let messages = query.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
            .unwrap().collect::<Result<Vec<_>, _>>().unwrap();
        assert_eq!(messages.iter().map(|(key, _)| key.as_str()).collect::<Vec<_>>(), ["lead", "pm"]);
        for (key, message) in &messages {
            assert!(message.contains(reason) && !message.contains('{'), "{language}, {key}: {message}");
        }

        let out = PathBuf::from(std::env::var_os("ADE_963_ARTIFACTS").unwrap());
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join(format!("{language}.json")), json!({
            "client": view["client"],
            "recovery": recovery,
            "notice_title": notice_title,
            "notice": notice,
        }).to_string()).unwrap();
        println!("{language}: role.list retained client_not_installed, desktop and both mailboxes named Claude Code");
    }
}
