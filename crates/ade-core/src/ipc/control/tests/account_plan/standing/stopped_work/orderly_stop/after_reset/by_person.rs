//! What whoever gave out the work hears when a person stops the agent, starts it again or removes it
//! (docs/contracts/tasks.md 2.4). The person knows what they did and gets no notice of it.
use super::super::super::super::restart::ended as end_reason;
use super::*;

/// The one line about a person's start.
#[track_caller]
fn started_once(core: &Core, work: &Work) {
    let started = work.notices(core, "worker_started");
    assert_eq!(started.len(), 1, "{started:?}");
    let (notice, text) = &started[0];
    assert_eq!(notice["n"], Value::Null, "{notice}");
    assert_eq!(notice["result"], Value::Null, "{notice}");
    let key = &work.key;
    let line = format!(
        "{key}: the work stays with worker. The person started it again.\n\
         Look: ade task show {key}, ade dialogue worker"
    );
    assert_eq!(*text, line);
}

/// The notices to the person that this core has sent.
fn notices_to_the_person(core: &Core) -> usize {
    let trace = core.trace.0.lock().unwrap();
    trace
        .iter()
        .filter(|event| match event.stage {
            Stage::Core(stage) => {
                stage.starts_with("notifications.owner_")
                    || matches!(
                        stage,
                        "notifications.turn_ended" | "notifications.gate_stop"
                    )
            }
            _ => false,
        })
        .count()
}

/// Event: the person stops a worker, and the lead would wait for its hand-in for hours.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_stop_and_their_next_start_are_each_told_once() {
    let mut team = Team::of("").await;
    let (role, work) = team.works("worker").await;
    two_looks(&team.core).await;
    let heard = notices_to_the_person(&team.core);
    stopped(&mut team.owner, &role).await;
    let (record, notice) = stopped_by_person(&team.core, &role, &work, false);
    work.told_once(&team.core, &record, &notice);
    two_looks(&team.core).await;
    work.told_once(&team.core, &record, &notice);
    assert_eq!(notices_to_the_person(&team.core), heard);
    team.restarts().await;
    two_looks(&team.core).await;
    work.told_once(&team.core, &record, &notice);
    person_hears_nothing(&team.core);
    assert!(work.notices(&team.core, "worker_started").is_empty());

    let _role = resumed(&team.core, &mut team.owner, &team.pair, role, json!({})).await;
    two_looks(&team.core).await;
    assert_eq!(work.ended(&team.core), Value::Null);
    started_once(&team.core, &work);
    assert_eq!(work.rows(&team.core), [record]);
    assert_eq!(work.told(&team.core).len(), 1);
}

/// Event: the power goes between the stop and its notice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_stop_that_the_core_had_not_told_is_told_at_the_next_start() {
    let mut team = Team::of("").await;
    let (role, work) = team.works("worker").await;
    stopped(&mut team.owner, &role).await;
    let (record, notice) = stopped_by_person(&team.core, &role, &work, false);
    let told = |core: &Core| work.told(core).into_iter().map(|(_, text)| text);
    assert_eq!(
        told(&team.core).collect::<Vec<_>>(),
        slice::from_ref(&notice)
    );
    team.restarts_after(|saved| {
        let untold = "UPDATE task_assignments SET worker_ended = NULL
             WHERE task_id = ?1 AND purpose = 'work'";
        assert_eq!(saved.execute(untold, [&work.task]).unwrap(), 1);
    })
    .await;
    for _ in 0..2 {
        two_looks(&team.core).await;
        assert_eq!(work.ended(&team.core), record);
        let both = [notice.clone(), notice.clone()];
        assert_eq!(told(&team.core).collect::<Vec<_>>(), both);
        team.restarts().await;
    }
}

/// Event: the client does not start. The agent is as down as before, and the next start is the one
/// that the lead hears of.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_that_fails_leaves_the_persons_stop_as_it_was_told() {
    let mut team = Team::of("").await;
    let (mut role, work) = team.works("worker").await;
    stopped(&mut team.owner, &role).await;
    let (record, notice) = stopped_by_person(&team.core, &role, &work, false);
    // Where the next generation keeps its settings. The tab's folder went with the stopped one.
    let state = team.core.service().platform.paths.dirs().state.clone();
    let folder = state
        .join("agents")
        .join(role.terminal["id"].as_str().unwrap());
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("2"), "taken").unwrap();
    let room = (2, now() + 300 * MINUTE);
    five_hour(&team.core, &team.pair.first, room, now());
    let args = json!({"role_id": role.id, "expect_generation": 1, "session": "resume",
        "grace_ms": 0});
    let refused = team
        .owner
        .mutation("agent.relaunch", args, Uuid::now_v7())
        .await;
    assert_eq!(refused["ok"], false, "{refused}");
    assert_no_launch(&team.core);
    let reason = end_reason(&team.core, &role, 2);
    assert_eq!(reason.as_deref(), Some("spawn_failed"), "{refused}");
    role.terminal["generation"] = json!(2);
    assert!(ended_at(&team.core, &role.terminal).is_some());
    for _ in 0..2 {
        two_looks(&team.core).await;
        work.told_once(&team.core, &record, &notice);
        assert!(work.notices(&team.core, "worker_started").is_empty());
        team.restarts().await;
    }

    let _role = resumed(&team.core, &mut team.owner, &team.pair, role, json!({})).await;
    assert_eq!(work.ended(&team.core), Value::Null);
    started_once(&team.core, &work);
    assert_eq!(work.told(&team.core).len(), 1);
}

/// Event: the person stops the agent at its limit and starts it again before the reset. The limit was
/// told before the stop, so only what comes of its reset is news.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_a_person_starts_again_at_the_same_limit_is_told_next_after_its_reset() {
    let mut team = team().await;
    let (role, work, limit) = at_its_limit(&mut team, "worker").await;
    stopped(&mut team.owner, &role).await;
    let stop = stopped_by_person(&team.core, &role, &work, true);
    told_after_the_limit(&team.core, &work, &limit, &stop);

    let role = resumed(&team.core, &mut team.owner, &team.pair, role, json!({})).await;
    started_once(&team.core, &work);
    assert_eq!(role.state(&team.core), "at_limit");
    let stands = json!({"reason": "at_limit", "evidence": "adapter_state",
        "until": limit["until"]});
    let at = says(&team, &work, &stands, 2, STOPPED_AT_LIMIT).await;
    assert_eq!(at, stop.0["at"], "it has not worked since then");

    let (since, reset) = (now() - 120 * MINUTE, now() - 11 * MINUTE);
    under_lock(&team.core, || {
        let moved = "UPDATE generations SET launch = json_set(launch,
                '$.adapter.binding.state_since', ?2, '$.adapter.binding.limit.resets_at', ?3,
                '$.adapter.carried_limit.since', ?4, '$.adapter.carried_limit.resets_at', ?5)
             WHERE terminal_id = ?1 AND n = 2";
        let terminal = role.terminal["id"].as_str();
        let times = params![terminal, timestamp(since), timestamp(reset), since, reset];
        assert_eq!(team.core.db().execute(moved, times).unwrap(), 1);
        let read_at = now() - 110 * MINUTE;
        team.pair.first.reading_at(&team.core, 100, reset, read_at);
    });
    given_an_hour_ago(&team.core, &work);
    let due = json!({"reason": "at_limit", "evidence": "adapter_state",
        "until": timestamp(reset), "wait_over": true});
    assert_eq!(says(&team, &work, &due, 3, DUE).await, at);
    started_once(&team.core, &work);
}

/// The lead has heard that the limit was due to reset, so the stop says nothing of that limit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_stop_after_the_reset_does_not_name_the_limit() {
    let mut team = team().await;
    let (role, work, _) = at_its_limit(&mut team, "worker").await;
    let reset = now() - 11 * MINUTE;
    two_hours_ago(&team.core, &team.pair, &[&role], reset);
    given_an_hour_ago(&team.core, &work);
    let due = json!({"reason": "at_limit", "evidence": "adapter_state",
        "until": timestamp(reset), "wait_over": true});
    says(&team, &work, &due, 2, DUE).await;

    stopped(&mut team.owner, &role).await;
    let (record, notice) = stopped_by_person(&team.core, &role, &work, false);
    let plain = json!({"reason": "stopped_by_person", "evidence": "process_exit"});
    says(&team, &work, &plain, 3, STOPPED).await;
    assert_eq!(work.ended(&team.core), record);
    assert_eq!(work.told(&team.core)[2].1, notice);
}

/// The person presses Stop on an agent whose end the lead has heard of.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_stop_of_an_agent_that_is_down_already_is_no_news() {
    let mut team = Team::of("").await;
    let (role, work) = team.works("worker").await;
    team.restarts().await;
    told_as_ended(&team.core, &role.terminal, &work, "worker");
    let args = json!({"role_id": role.id, "expect_generation": 1, "grace_ms": 0});
    let answer = team
        .owner
        .mutation("agent.stop", args, Uuid::now_v7())
        .await;
    assert_eq!(ok(&answer)["outcome"], "already_exited", "{answer}");
    // It ran when the core stopped, so its tab came back as lost.
    assert_eq!(answer["result"]["terminal"]["state"], "lost", "{answer}");
    for _ in 0..2 {
        two_looks(&team.core).await;
        told_as_ended(&team.core, &role.terminal, &work, "worker");
        team.restarts().await;
    }
}

/// Another lead, on its own connection, with a worker that it has started and given work to.
async fn a_boss_with_a_worker(team: &mut Team) -> (Client, Value, Launch, Work) {
    let (project, pair) = (team.pair.project.clone(), &team.pair);
    let (seat, launch) = team
        .core
        .launch(&mut team.owner, &project, &pair.second.id, "boss", "lead")
        .await;
    let mut giver = Lead::of(&team.core, &project, &seat, &launch).await;
    let (mut boss, _) = team.core.capability(&launch).await;
    let (started, launch) = team
        .core
        .launch(&mut boss, &project, &pair.first.id, "worker", "worker")
        .await;
    let work = giver.gives(&started).await;
    (boss, started, launch, work)
}

/// The lead's own stop and start are no news to it. After a person's stop, the person must resume.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_and_a_start_by_a_lead_tell_nobody() {
    let mut team = Team::of("").await;
    let (mut boss, started, launch, work) = a_boss_with_a_worker(&mut team).await;
    let terminal = started["terminal"].clone();
    let mut peer = verified_claude(&team.core, &terminal, &launch, false).await;
    idle(&team.core, &mut peer, &terminal, &launch).await;
    let mut role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    stopped(&mut boss, &role).await;
    two_looks(&team.core).await;
    told_nothing(&team.core, &work);
    role = resumed(&team.core, &mut boss, &team.pair, role, json!({})).await;
    two_looks(&team.core).await;
    told_nothing(&team.core, &work);
    assert!(work.notices(&team.core, "worker_started").is_empty());

    stopped(&mut team.owner, &role).await;
    let (record, notice) = stopped_by_person(&team.core, &role, &work, false);
    work.told_once(&team.core, &record, &notice);
    let args = json!({"role_id":role.id, "expect_generation":role.terminal["generation"],
        "session":"resume", "grace_ms":0});
    let refused = boss.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    assert_eq!(
        refused["error"]["details"]["reason"], "stopped_by_person",
        "{refused}"
    );
    assert_no_launch(&team.core);
    assert!(work.notices(&team.core, "worker_started").is_empty());
    let _role = resumed(&team.core, &mut team.owner, &team.pair, role, json!({})).await;
    two_looks(&team.core).await;
    assert_eq!(work.ended(&team.core), Value::Null);
    assert_eq!(work.told(&team.core).len(), 1);
    started_once(&team.core, &work);
}

/// A lead's stop is told to nobody, and a person who presses Stop after it stops nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_stop_after_a_leads_own_is_no_news() {
    let mut team = Team::of("").await;
    let (mut boss, started, launch, work) = a_boss_with_a_worker(&mut team).await;
    let terminal = started["terminal"].clone();
    let mut peer = verified_claude(&team.core, &terminal, &launch, false).await;
    idle(&team.core, &mut peer, &terminal, &launch).await;
    let role = Role {
        id: started["role"]["id"].clone(),
        terminal,
        launch,
        peer,
    };
    stopped(&mut boss, &role).await;
    two_looks(&team.core).await;
    told_nothing(&team.core, &work);
    let args = json!({"role_id": role.id, "expect_generation": role.terminal["generation"],
        "grace_ms": 0});
    let answer = team
        .owner
        .mutation("agent.stop", args, Uuid::now_v7())
        .await;
    assert_eq!(ok(&answer)["outcome"], "already_exited", "{answer}");
    two_looks(&team.core).await;
    told_nothing(&team.core, &work);
}

/// Event: a lead stops its worker at the limit and adehq runs on. That stop is not told, so the lead
/// hears after the reset that the worker is down. No other agent has ended, so nobody looks at ended
/// ones until this stop, and nothing but its end begins those looks again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_a_lead_stopped_at_its_limit_is_told_after_its_reset() {
    let mut team = team().await;
    let (mut boss, started, launch, work) = a_boss_with_a_worker(&mut team).await;
    let mut role = Role::reaches_its_limit(&team.core, &started, launch).await;
    used_up(&team.core, &mut role, now() + 60 * MINUTE).await;
    wait("the limit on the work", || {
        (work.told(&team.core).len() == 1).then_some(())
    })
    .await;
    let limit = work.ended(&team.core);
    two_looks(&team.core).await;
    stopped(&mut boss, &role).await;
    two_looks(&team.core).await;
    assert_eq!(work.ended(&team.core), limit);
    assert_eq!(work.told(&team.core).len(), 1);

    let reset = timestamp(now() - 11 * MINUTE);
    under_lock(&team.core, || {
        let moved = "UPDATE task_assignments
             SET worker_ended = json_set(worker_ended, '$.until', ?2)
             WHERE task_id = ?1 AND purpose = 'work'";
        let moved = team.core.db().execute(moved, params![work.task, reset]);
        assert_eq!(moved.unwrap(), 1);
    });
    let due = json!({"reason": "at_limit", "evidence": "process_exit",
        "until": reset, "wait_over": true});
    let at = says(&team, &work, &due, 2, DUE_DOWN).await;
    assert_eq!(at, limit["at"], "it has stood since then");
    assert_no_launch(&team.core);
}

/// The texts of the notices about work that was taken back, to the lead of this team.
fn taken_back(team: &Team, work: &Work) -> Vec<String> {
    let db = team.core.db();
    let mut rows = db
        .prepare(
            "SELECT text FROM messages WHERE task_id = ?1 AND to_role_id = ?2
                 AND json_extract(notice, '$.event') = 'withdrawn' ORDER BY id",
        )
        .unwrap();
    rows.query_map(
        params![work.task, team.seat["role"]["id"].as_str()],
        |row| row.get(0),
    )
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

/// Nobody can start that agent again, so the task needs another one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_a_person_removes_is_told_once_as_removed_by_them() {
    for stopped_before in [false, true] {
        let mut team = Team::of("").await;
        let (role, work) = team.works("worker").await;
        if stopped_before {
            stopped(&mut team.owner, &role).await;
        }
        let stops = work.told(&team.core);
        assert_eq!(stops.len(), usize::from(stopped_before));
        let remove = json!({"role_id": role.id});
        let removed = team
            .owner
            .mutation("role.remove", remove, Uuid::now_v7())
            .await;
        ok(&removed);
        let key = &work.key;
        let line = format!(
            "{key}: the work by worker ended. The person removed it.\nLook: ade task show {key}"
        );
        for _ in 0..2 {
            two_looks(&team.core).await;
            assert_eq!(taken_back(&team, &work), slice::from_ref(&line));
            assert_eq!(work.told(&team.core), stops, "the line of the stop stays");
            team.restarts().await;
        }
    }
}

/// The removal of a whole project ends every work in it, and says nothing of the person.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_removal_of_a_project_tells_nobody_who_removed_the_agents() {
    let mut team = Team::of("").await;
    let (role, work) = team.works("worker").await;
    stopped(&mut team.owner, &role).await;
    let seat = stop(&team.seat);
    ok(&team
        .owner
        .mutation("agent.stop", seat, Uuid::now_v7())
        .await);
    let stops = work.told(&team.core);
    assert_eq!(stops.len(), 1);
    let remove = json!({"project_id": team.pair.project});
    let removed = team
        .owner
        .mutation("project.remove", remove, Uuid::now_v7())
        .await;
    ok(&removed);
    let texts = taken_back(&team, &work);
    assert_eq!(texts, [format!("{}: role_removed", work.key)]);
    assert_eq!(work.told(&team.core), stops);
}

/// Event: adehq restarts while the worker stands at its limit, and the person presses Stop before the
/// reset. Where the core would have gone on with it, the lead would wait for that. Where nothing
/// would have, the stop is no news.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_stop_of_a_worker_that_waits_for_its_reset_is_told_once() {
    for waits in [true, false] {
        let mut team = team().await;
        let (role, work, limit) = at_its_limit(&mut team, "worker").await;
        if waits {
            let recovery = json!({"role_id": role.id, "on_reboot": false, "on_reset": true,
                "on_crash": false, "authority": "ade", "expect_revision": 0});
            ok(&team.owner.req("role.recovery.set", recovery).await);
        }
        team.restarts().await;
        two_looks(&team.core).await;
        assert_eq!(work.told(&team.core).len(), 1, "{waits}");
        let args = json!({"role_id": role.id, "expect_generation": 1, "grace_ms": 0});
        let answer = team
            .owner
            .mutation("agent.stop", args, Uuid::now_v7())
            .await;
        assert_eq!(ok(&answer)["outcome"], "already_exited", "{answer}");
        for _ in 0..2 {
            two_looks(&team.core).await;
            let told = work.told(&team.core);
            if waits {
                assert_eq!(told.len(), 2, "{told:?}");
                let at = millis(&work.ended(&team.core)["at"]);
                let record = json!({"reason": "stopped_by_person", "evidence": "process_exit",
                    "at": timestamp(at), "at_limit": true});
                assert_eq!(work.ended(&team.core), record);
                let line = work.notice("worker", STOPPED_AT_LIMIT, at, None, at);
                assert_eq!(told[1].1, line);
            } else {
                assert_eq!(told.len(), 1, "{told:?}");
                assert_eq!(work.ended(&team.core)["reason"], limit["reason"]);
            }
            team.restarts().await;
        }
        assert_no_launch(&team.core);
    }
}
