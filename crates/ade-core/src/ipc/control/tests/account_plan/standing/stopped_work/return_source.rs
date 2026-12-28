//! Copy consent follows the account that last ran the exact conversation.
use super::{
    own_stops::{Worker, far_reset, reset_comes},
    *,
};

fn recovery_core() -> Core {
    Core::start_fixture(
        FakeContainment::Cgroup,
        &format!("{RECOVERY}move_confirm_ms = 5000\n"),
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    )
}

async fn recover_on_reset(owner: &mut Client, started: &Value) {
    ok(&owner
        .req(
            "role.recovery.set",
            json!({
                "role_id": started["role"]["id"], "on_reboot": false, "on_reset": true,
                "on_crash": false, "authority": "ade", "expect_revision": 0,
            }),
        )
        .await);
}

fn source(core: &Core, terminal: &Value) -> Option<String> {
    let service = core.service();
    let db = service.store_handle().unwrap();
    let store = db.lock().unwrap();
    service
        .pty
        .resume_source_of(&store, terminal["id"].as_str().unwrap())
}

fn generation_two(core: &Core, terminal: &Value) -> Option<(Option<String>, bool)> {
    core.db().query_row(
        "SELECT end_reason, process IS NOT NULL FROM generations WHERE terminal_id = ?1 AND n = 2",
        [terminal["id"].as_str().unwrap()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).ok()
}

pub(super) fn assert_not_approved(core: &Core, pair: &Pair, target: &Account) {
    let service = core.service();
    let db = service.store_handle().unwrap();
    assert!(
        !db.lock()
            .unwrap()
            .allows_claude_copy(&pair.project, &target.id)
            .unwrap()
    );
}

async fn failed_spare() -> (Core, Pair, Worker, i64) {
    failed_spare_during(false).await
}

async fn failed_spare_during(window_close: bool) -> (Core, Pair, Worker, i64) {
    let core = recovery_core();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    if !window_close {
        recover_on_reset(&mut owner, &worker.started).await;
    }
    let terminal = &worker.started["terminal"];
    let reset = far_reset();

    // The first copy is intentional. Wait until its admitted launch has a spare
    // binding, then make it fail the same eligibility check as the reported case.
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    let service = core.service();
    let lock = service.before_launch(&pair.second.id);
    let (ready, acquired) = mpsc::sync_channel(0);
    let (release, released) = mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        let _held = lock.lock().unwrap();
        if ready.send(()).is_ok() {
            // Dropping the sender also releases the guard if the scene ends early.
            let _ = released.recv();
        }
    });
    acquired.recv_timeout(BOUND).expect("the spare launch lock");
    under_lock(&core, || pair.first.reading(&core, 60, reset));
    plan(
        &core,
        &pair.project,
        &[(&pair.first, Some(50)), (&pair.second, None)],
        &[],
        true,
    );
    let runtime = tokio::runtime::Handle::current();
    let project = pair.project.clone();
    let check = std::thread::spawn(move || {
        let _inside = runtime.enter();
        service
            .pty
            .check_gates(&service, GateScope::Project(project));
    });
    wait_blocking("the spare admitted without a process", || {
        generation_two(&core, terminal) == Some((None, false))
    });
    under_lock(&core, || pair.second.reading(&core, 100, reset));
    if window_close {
        let close = owner
            .mutation("core.prepare_window_close", json!({}), Uuid::now_v7())
            .await;
        assert_eq!(
            ok(&close)["failures"].as_array().unwrap().len(),
            1,
            "{close}"
        );
    }
    drop(release);
    holder.join().unwrap();
    check.join().unwrap();
    wait("the failed move", || {
        (move_states(&core, terminal) == ["failed"]).then_some(())
    })
    .await;
    assert_eq!(
        generation_two(&core, terminal),
        Some((Some("spawn_failed".into()), false))
    );
    assert_no_launch(&core);
    if window_close {
        let cancel = owner.req("core.cancel_window_close", json!({})).await;
        ok(&cancel);
        let waiting: i64 = core
            .db()
            .query_row(
                "SELECT generation FROM window_restore_limits WHERE terminal_id = ?1",
                [terminal["id"].as_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(waiting, 2);
    }
    (core, pair, worker, reset)
}

fn due(core: &Core, readings: impl FnOnce()) {
    under_lock(core, || {
        readings();
        core.db()
            .execute(
                "UPDATE recovery_episodes SET due_at = 0 WHERE state = 'waiting'",
                [],
            )
            .unwrap();
    });
}

async fn waits_for_copy(core: &Core, terminal: &Value, target: &Account) {
    wait("copy consent for the selected account", || {
        core.db()
            .query_row(
                "SELECT current_generation FROM recovery_episodes
             WHERE terminal_id = ?1 AND state = 'waiting' AND wait_reason = 'claude_copy_approval'
             AND account_id = ?2",
                params![terminal["id"].as_str().unwrap(), target.id],
                |row| row.get::<_, i64>(0),
            )
            .ok()
            .filter(|generation| *generation == 2)
    })
    .await;
    assert_no_launch(core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_spare_refused_before_spawn_returns_home_without_copy_consent() {
    let (core, pair, worker, reset) = failed_spare().await;
    let terminal = &worker.started["terminal"];
    assert_eq!(source(&core, terminal), Some(pair.first.id.clone()));
    assert_not_approved(&core, &pair, &pair.first);
    reset_comes(&core, reset);
    due(&core, || {
        pair.first.reading(&core, 20, far_reset());
        pair.second.reading(&core, 100, far_reset());
    });
    let next = last_launch(&core);
    assert_resume(&next, &pair.first, &worker.launch);
    wait("the return generation", || {
        terminal_generation(&core, terminal, 3)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_manual_move_after_window_restore_waits_can_resume_at_home() {
    let (core, pair, worker, reset) = failed_spare_during(true).await;
    let terminal = &worker.started["terminal"];
    assert_eq!(source(&core, terminal), Some(pair.first.id.clone()));
    assert_not_approved(&core, &pair, &pair.first);
    reset_comes(&core, reset);
    under_lock(&core, || {
        pair.first.reading(&core, 20, far_reset());
        pair.second.reading(&core, 100, far_reset());
    });

    let mut owner = core.owner().await;
    let args = json!({"terminal_id": terminal["id"], "expect_generation": 2,
        "to_account_id": pair.first.id});
    let moved = owner.mutation("account.move", args, Uuid::now_v7()).await;
    ok(&moved);
    let next = last_launch(&core);
    assert_resume(&next, &pair.first, &worker.launch);
    let next_terminal = wait("home running again", || {
        terminal_generation(&core, terminal, 3)
    })
    .await;
    let _peer = verified_claude(&core, &next_terminal, &next, true).await;
    wait("the manual return finished", || {
        (move_states(&core, terminal) == ["failed", "done"]).then_some(())
    })
    .await;
    let copied: bool = core.db().query_row(
        "SELECT carried IS NOT NULL FROM account_moves WHERE terminal_id = ?1 AND generation = 2",
        [terminal["id"].as_str().unwrap()],
        |row| row.get(0),
    ).unwrap();
    assert!(!copied);
    assert_not_approved(&core, &pair, &pair.first);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_spare_that_continued_requires_copy_consent_to_return_home() {
    let core = recovery_core();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    approve_claude_copy(&core, &pair.project, &[&pair.second]);
    let reset = far_reset();
    let (started, spare, mut peer) = move_at_gate(&core, &mut owner, &pair, reset).await;
    let current = json!({"id":started["terminal"]["id"], "generation":2});
    assert!(generation_two(&core, &current).unwrap().1);

    // Only the spare has this continuation. The original still has the earlier transcript.
    let line = json!({"type":"assistant", "timestamp":timestamp(now()),
        "sessionId":spare.session, "uuid":Uuid::now_v7(),
        "message":{"role":"assistant","content":[{"type":"text","text":"Continued on the spare"}]}});
    let path = transcript(&spare);
    let old = fs::read_to_string(&path).unwrap();
    fs::write(&path, format!("{old}{line}\n")).unwrap();
    hook(
        &mut peer,
        &current,
        "Stop",
        json!({
            "hook_event_name":"Stop", "session_id":spare.session, "background_tasks":[],
        }),
    )
    .await;
    idle(&core, &mut peer, &current, &spare).await;

    recover_on_reset(&mut owner, &started).await;
    let members = [(&pair.first, None), (&pair.second, None)];
    plan(&core, &pair.project, &members, &[], false);
    under_lock(&core, || pair.second.reading(&core, 100, reset));
    check_gates(&core, &pair.project);
    wait("the continued spare has stopped", || {
        generation_two(&core, &current)?.0
    })
    .await;
    assert_eq!(source(&core, &current), Some(pair.second.id.clone()));
    assert_not_approved(&core, &pair, &pair.first);
    reset_comes(&core, reset);
    plan(&core, &pair.project, &members, &[], true);
    due(&core, || {
        pair.first.reading(&core, 20, far_reset());
        pair.second.reading(&core, 100, far_reset());
    });
    waits_for_copy(&core, &current, &pair.first).await;
    let original = pair
        .first
        .home
        .join(path.strip_prefix(&pair.second.home).unwrap());
    assert_eq!(fs::read_to_string(&original).unwrap(), old);
    approve_claude_copy(&core, &pair.project, &[&pair.first]);
    due(&core, || {});
    let next = last_launch(&core);
    assert_resume(&next, &pair.first, &spare);
    assert_eq!(fs::read(&original).unwrap(), fs::read(&path).unwrap());
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_spare_fails_a_third_account_requires_consent_and_copies_from_home() {
    for equal_transcript in [false, true] {
        third_account_requires_consent(equal_transcript).await;
    }
}

async fn third_account_requires_consent(equal_transcript: bool) {
    let (core, pair, worker, _) = failed_spare().await;
    let terminal = &worker.started["terminal"];
    let mut owner = core.owner().await;
    let third =
        Account::register(&core, &mut owner, "third", AccountClient::ClaudeCode, false).await;
    assert_eq!(source(&core, terminal), Some(pair.first.id.clone()));
    let original = transcript(&worker.launch);
    let relative = original.strip_prefix(&pair.first.home).unwrap();
    // The aborted move may have staged history. Recovery on the third account
    // must still work with only the original transcript available.
    let staged = pair.second.home.join(relative);
    if staged.exists() {
        fs::remove_file(staged).unwrap();
    }
    let target = third.home.join(relative);
    if equal_transcript {
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::copy(&original, &target).unwrap();
    }
    under_lock(&core, || third.reading(&core, 20, far_reset()));
    let members = [
        (&pair.first, Some(50)),
        (&pair.second, None),
        (&third, None),
    ];
    plan(&core, &pair.project, &members, &[], true);
    assert_not_approved(&core, &pair, &third);
    due(&core, || {});
    waits_for_copy(&core, terminal, &third).await;
    if equal_transcript {
        assert_eq!(fs::read(&target).unwrap(), fs::read(&original).unwrap());
    } else {
        assert!(!target.exists());
    }
    approve_claude_copy(&core, &pair.project, &[&third]);
    due(&core, || {});
    let next = last_launch(&core);
    assert_resume(&next, &third, &worker.launch);
    assert_eq!(
        fs::read(third.home.join(relative)).unwrap(),
        fs::read(original).unwrap()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_spare_waits_for_an_eligible_account_and_gives_up_after_a_day() {
    let (core, pair, worker, _) = failed_spare().await;
    let role = worker.started["role"]["id"].as_str().unwrap();
    let terminal = &worker.started["terminal"];
    assert_eq!(source(&core, terminal), Some(pair.first.id.clone()));

    // Home stays over its project share. The spare has room, but the picker
    // cannot use it after the registered folder's identity changes.
    due(&core, || {
        assert_eq!(
            core.db()
                .execute(
                    "UPDATE accounts SET home_file_id = ?1 WHERE id = ?2",
                    params!["fixture-prior-home-id", pair.second.id],
                )
                .unwrap(),
            1
        );
        pair.second.reading(&core, 20, far_reset());
    });
    let store = core.service().store_handle().unwrap();
    let visible = wait("the wait for an eligible recovery account", || {
        let store = store.lock().unwrap();
        let episode = store.open_episode(role).unwrap()?;
        if episode.wait_reason.as_deref() != Some("no_resume_account") {
            return None;
        }
        assert_eq!(episode.account_id.as_deref(), Some(pair.second.id.as_str()));
        assert_eq!(episode.current_generation, 2);
        assert!(episode.due_at.is_some_and(|due| due <= episode.deadline_at));
        store.role_recovery_view(role).unwrap()
    })
    .await;
    assert_eq!(visible.waiting.as_deref(), Some("no_resume_account"));
    assert!(visible.next_check_at.is_some());
    assert_no_launch(&core);

    due(&core, || {
        assert_eq!(
            core.db()
                .execute(
                    "UPDATE recovery_episodes SET wait_started_at = wait_started_at - ?2
                     WHERE role_id = ?1 AND state = 'waiting' AND wait_reason = 'no_resume_account'",
                    params![role, 24 * 60 * MINUTE],
                )
                .unwrap(),
            1
        );
    });
    wait(
        "the recovery that ran out of time without an eligible account",
        || {
            let store = store.lock().unwrap();
            let visible = store.role_recovery_view(role).unwrap()?;
            let last = visible.last?;
            (visible.waiting.is_none() && last.reason.as_deref() == Some("no_resume_account"))
                .then_some(())
        },
    )
    .await;
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hold_after_a_spare_failed_before_spawn_names_the_account_that_ran() {
    use crate::ipc::control::tests::account_plan::holds;
    use crate::wire::accounts::{MoveSignal, MoveSkipReason};

    let (core, pair, worker, reset) = failed_spare().await;
    let terminal = &worker.started["terminal"];
    let store = holds::store(&core);
    holds::write_hold(&store, &pair.first.id, now() + 60 * MINUTE);
    reset_comes(&core, reset);
    due(&core, || {
        pair.first.reading(&core, 20, far_reset());
        pair.second.reading(&core, 100, far_reset());
    });

    let block = wait("the hold after the failed move", || {
        store
            .lock()
            .unwrap()
            .active_move_block(terminal["id"].as_str().unwrap())
            .unwrap()
            .filter(|block| block.evidence.signal == MoveSignal::AccountHeld)
    })
    .await;
    assert_eq!(block.from_account_id, pair.first.id);
    let held: Vec<_> = block
        .skipped
        .iter()
        .filter(|skip| skip.reason == MoveSkipReason::AccountHeld)
        .map(|skip| &skip.account_id)
        .collect();
    assert_eq!(held, [&pair.first.id]);
    assert_no_launch(&core);
}
