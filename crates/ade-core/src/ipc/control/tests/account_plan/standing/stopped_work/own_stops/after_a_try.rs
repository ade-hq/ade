//! What the task says after a try of a recovery has failed: the stop that the try was made for, and
//! `exited` only where the agent's own process ended (docs/contracts/tasks.md 2.4).
use super::*;
use ade_platform::{HostOs, host_os};

/// A recovery that waits ten minutes after a failed try, so that what the try leaves is read before
/// another one begins. A try has `confirm_ms` to show its session.
fn one_try_at_a_time(confirm_ms: u32) -> Core {
    let confirm = format!("recovery_confirm_ms = {confirm_ms}");
    let config = RECOVERY
        .replace("recovery_confirm_ms = 5000", &confirm)
        .replace("recovery_retry_ms = 10", "recovery_retry_ms = 600000")
        .replace("recovery_watch_ms = 300", "recovery_watch_ms = 600000");
    let config = format!("{config}move_confirm_ms = 5000\n");
    Core::start_fixture(
        FakeContainment::Cgroup,
        &config,
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    )
}

/// Claude Code is never asked for an account's limits on Windows. There the announced time alone
/// brings a try (docs/contracts/recovery.md, "Limits and resets"), and a reading with room that
/// comes after it brings another.
pub(super) fn never_asked() -> bool {
    host_os() == HostOs::Windows
}

#[derive(Clone, Copy)]
enum Bound {
    /// The project's share of the first account; the second one is full.
    Share,
    /// The vendor's limit; the plan moves nobody.
    Vendor,
    /// The vendor's limit; the second account is full too.
    NoAccount,
}

/// An agent that adehq stopped, with the recovery on and with what its task said then.
struct Stopped {
    core: Core,
    owner: Client,
    pair: Pair,
    worker: Worker,
    reset: i64,
    record: Value,
}

/// The reset of the first account comes when the case says so.
async fn stopped_at(bound: Bound, confirm_ms: u32, mortal: bool) -> Stopped {
    let mut core = one_try_at_a_time(confirm_ms);
    if mortal {
        Mortal::install(&mut core);
    }
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    let recovery = json!({"role_id": worker.started["role"]["id"], "on_reboot": false,
        "on_reset": true, "on_crash": true, "authority": "ade", "expect_revision": 0});
    ok(&owner.req("role.recovery.set", recovery).await);
    let reset = far_reset();
    let (moves, share, used) = match bound {
        Bound::Share => (true, Some(50), 60),
        Bound::Vendor => (false, None, 100),
        Bound::NoAccount => (true, None, 100),
    };
    nowhere_to_go(&core, &pair, moves, share);
    under_lock(&core, || pair.first.reading(&core, used, reset));
    check_gates(&core, &pair.project);
    stopped(&core, &worker.terminal).await;
    wait("the notice", || {
        (!worker.work.told(&core).is_empty()).then_some(())
    })
    .await;
    two_looks(&core).await;
    let record = worker.work.ended(&core);
    assert_eq!(record["goes_on"], true, "{record}");
    Stopped {
        core,
        owner,
        pair,
        worker,
        reset,
        record,
    }
}

impl Stopped {
    /// The first account's reset passes and it has room. A record that named that reset names the
    /// time at which it came.
    async fn reset_passes(&mut self) {
        let later = now() + 300 * MINUTE;
        let came = past_reset(&self.core, self.reset, || {
            self.pair.first.reading(&self.core, 20, later);
        })
        .await;
        if self.record["until"] == json!(timestamp(self.reset)) {
            self.record["until"] = json!(timestamp(came));
        }
        self.reset = came;
    }

    /// The reset passes and a try fails, and nothing is left to happen at once. Where nobody can
    /// ask the account, that is the second of the episode's three tries.
    async fn reset_passes_and_a_try_fails(&mut self) {
        if !never_asked() {
            self.reset_passes().await;
            written_off_once(&self.core).await;
            return;
        }
        let came = reset_comes(&self.core, self.reset);
        wait("the try at the announced time", || {
            (written_off(&self.core) == 1).then_some(())
        })
        .await;
        let later = now() + 300 * MINUTE;
        under_lock(&self.core, || {
            self.pair.first.reading(&self.core, 20, later);
            looks_again(&self.core);
        });
        wait("the try after the reading", || {
            (written_off(&self.core) == 2).then_some(())
        })
        .await;
        two_looks(&self.core).await;
        if self.record["until"] == json!(timestamp(self.reset)) {
            self.record["until"] = json!(timestamp(came));
        }
        self.reset = came;
    }

    /// The record without these fields.
    fn without(&self, fields: &[&str]) -> Value {
        let mut record = self.record.clone();
        for field in fields {
            record.as_object_mut().unwrap().remove(*field);
        }
        record
    }

    /// The task says `record`, and nobody has heard of the try: one notice and one journal line.
    #[track_caller]
    fn says(&self, record: &Value) {
        says(&self.core, &self.worker.work, record);
    }
}

#[track_caller]
fn says(core: &Core, work: &Work, record: &Value) {
    assert_eq!(work.ended(core), *record);
    assert_eq!(work.told(core).len(), 1);
    assert_eq!(work.rows(core).len(), 1);
}

async fn written_off_once(core: &Core) {
    wait("the try that failed", || {
        (written_off(core) == 1).then_some(())
    })
    .await;
    two_looks(core).await;
}

/// Event: the client of a try ends at its start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_try_at_a_share_stop_says_that_stop_again() {
    let mut at = stopped_at(Bound::Share, 5000, false).await;
    ends_at_its_start(&at.core, None);
    at.reset_passes_and_a_try_fails().await;
    let expected = at.without(&["until"]);
    at.says(&expected);
    at.core.restart();
    two_looks(&at.core).await;
    at.says(&expected);
}

/// Event: the client of a try stays and never shows its session, and adehq stops it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_that_shows_no_session_says_that_stop_again() {
    let mut at = stopped_at(Bound::Share, 1000, false).await;
    ends_at_its_start(&at.core, Some(1));
    at.reset_passes().await;
    written_off_once(&at.core).await;
    at.says(&at.without(&["until"]));
}

/// Event: the client's program is gone between the choice of the try and its start.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_that_does_not_start_says_that_stop_again() {
    let at = stopped_at(Bound::Share, 5000, false).await;
    // Where nobody can ask the account, the try to hold up is the one at the announced time.
    if !never_asked() {
        past_reset(&at.core, at.reset, || {}).await;
    }
    let launch_lock = at.core.service().before_launch(&at.pair.first.id);
    {
        let held = launch_lock.lock().unwrap();
        if never_asked() {
            reset_comes(&at.core, at.reset);
        } else {
            under_lock(&at.core, || {
                let later = now() + 300 * MINUTE;
                at.pair.first.reading(&at.core, 20, later);
                looks_again(&at.core);
            });
        }
        wait_blocking("the try", || {
            second_end(&at.core, &at.worker.terminal).is_some()
        });
        let (program, aside) = client(&at.core);
        at.core.machine.move_program(&program, &aside);
        drop(held);
    }
    written_off_once(&at.core).await;
    let ended = second_end(&at.core, &at.worker.terminal);
    assert_eq!(ended, Some(Some("spawn_failed".into())));
    at.says(&at.without(&["until"]));
}

/// Event: the core is restarted while a try waits for its session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_at_a_share_stop_cut_by_a_restart_says_that_stop_again() {
    let mut at = stopped_at(Bound::Share, 15_000, false).await;
    let starts = ends_at_its_start(&at.core, Some(1));
    at.reset_passes().await;
    wait("the try", || {
        (starts.lock().unwrap().len() == 1).then_some(())
    })
    .await;
    assert_eq!(written_off(&at.core), 0, "the try still waits");
    at.core.restart();
    written_off_once(&at.core).await;
    at.says(&at.without(&["until"]));
}

/// Event: every try on the second account fails before the first one resets, and the last try waits
/// for that reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tries_before_the_reset_keep_the_reason_and_its_time() {
    let (core, _pair, worker, reset, _) = tries_spent_on_the_second_account().await;
    let told = worker.work.rows(&core);
    let record = json!({"reason": "gate_stop", "evidence": "adapter_state",
        "gate": "five_hour_share", "goes_on": true, "until": timestamp(reset),
        "at": told[0]["at"]});
    says(&core, &worker.work, &record);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_try_at_a_vendor_limit_says_the_limit_again() {
    let mut at = stopped_at(Bound::Vendor, 5000, false).await;
    assert_eq!(at.record["reason"], "at_limit", "{}", at.record);
    ends_at_its_start(&at.core, None);
    at.reset_passes_and_a_try_fails().await;
    at.says(&at.record);
    at.core.restart();
    two_looks(&at.core).await;
    at.says(&at.record);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_at_a_vendor_limit_cut_by_a_restart_says_the_limit_again() {
    let mut at = stopped_at(Bound::Vendor, 15_000, false).await;
    let starts = ends_at_its_start(&at.core, Some(1));
    at.reset_passes().await;
    wait("the try", || {
        (starts.lock().unwrap().len() == 1).then_some(())
    })
    .await;
    at.core.restart();
    written_off_once(&at.core).await;
    at.says(&at.record);
}

/// Event: the one notice after the reset has been given, and a try fails after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_try_after_the_reset_was_told_tells_nothing_more() {
    let mut at = stopped_at(Bound::Vendor, 5000, false).await;
    under_lock(&at.core, || {
        let told = "UPDATE task_assignments
             SET worker_ended = json_set(worker_ended, '$.wait_over', json('true'))
             WHERE task_id = ?1 AND purpose = 'work'";
        let told = at.core.db().execute(told, [&at.worker.work.task]);
        assert_eq!(told.unwrap(), 1);
    });
    ends_at_its_start(&at.core, None);
    at.reset_passes_and_a_try_fails().await;
    let mut record = at.record.clone();
    record["wait_over"] = json!(true);
    at.says(&record);
}

/// Event: the agent stands with no account that could take it, and a try fails.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_try_of_an_agent_without_an_account_says_so_again() {
    let mut at = stopped_at(Bound::NoAccount, 5000, false).await;
    assert_eq!(at.record["reason"], "no_account", "{}", at.record);
    ends_at_its_start(&at.core, None);
    at.reset_passes_and_a_try_fails().await;
    let record = at.worker.work.ended(&at.core);
    let kept = |record: &Value| {
        let fields = ["reason", "evidence", "at", "goes_on"];
        fields.map(|field| record[field].clone())
    };
    assert_eq!(kept(&record), kept(&at.record), "{record}");
    assert_eq!(record["until"], Value::Null, "{record}");
    assert_eq!(at.worker.work.told(&at.core).len(), 1);
    assert_eq!(at.worker.work.rows(&at.core).len(), 1);
}

/// A worker whose process ended with an error, with its task, and what was told of that.
async fn crashed_worker(confirm_ms: u32) -> (Core, Client, Lead, Role, Work, Value) {
    let mut core = one_try_at_a_time(confirm_ms);
    Mortal::install(&mut core);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let mut boss = lead(&core, &mut owner, &pair, "lead").await;
    let (role, work) = crashes(&core, &mut owner, &pair, &mut boss, "worker").await;
    let told = work.rows(&core)[0].clone();
    assert_eq!(told["reason"], "exited", "{told}");
    (core, owner, boss, role, work, told)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_after_a_crash_that_shows_no_session_says_exited_again() {
    let (core, _owner, _boss, _role, work, told) = crashed_worker(1000).await;
    written_off_once(&core).await;
    says(&core, &work, &told);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_after_a_crash_cut_by_a_restart_says_exited_again() {
    let (mut core, _owner, _boss, role, work, told) = crashed_worker(15_000).await;
    wait("the try", || {
        (second_end(&core, &role.terminal) == Some(None)).then_some(())
    })
    .await;
    core.restart();
    written_off_once(&core).await;
    says(&core, &work, &told);
}

/// Event: a try shows its session, its process ends while the recovery still watches it, and the
/// next try, which the recovery begins at once, fails. The record says that end, not the stop before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_attempt_that_ends_within_its_watch_says_exited() {
    let mut at = stopped_at(Bound::Share, 5000, true).await;
    at.reset_passes().await;
    let next = last_launch(&at.core);
    let current = json!({"id": at.worker.terminal["id"], "generation": 2});
    let mut peer = verified_claude(&at.core, &current, &next, true).await;
    let prompt = json!({"hook_event_name": "UserPromptSubmit", "prompt": "Go on",
        "session_id": next.session});
    hook(&mut peer, &current, "UserPromptSubmit", prompt).await;
    let watched = "recovery_episodes WHERE state = 'watching'";
    wait("the watch", || {
        (counted_rows(&at.core, watched) == 1).then_some(())
    })
    .await;
    ends_at_its_start(&at.core, None);
    let id = current["id"].as_str().unwrap();
    at.core.service().pty.test_type(id, b"exit\r");
    // The history has the proof of the first try and then the failure of the second.
    wait("the next try that failed", || {
        (written_off(&at.core) == 2).then_some(())
    })
    .await;
    two_looks(&at.core).await;
    let time = |column: &str, n: i64| -> i64 {
        let time = format!("SELECT {column} FROM generations WHERE terminal_id = ?1 AND n = ?2");
        at.core
            .db()
            .query_row(&time, params![id, n], |row| row.get(0))
            .expect("the generation")
    };
    let record = at.worker.work.ended(&at.core);
    let said = millis(&record["at"]);
    assert!(
        time("ended_at", 2) <= said && said <= time("started_at", 3),
        "the end of generation 2: {record}"
    );
    let expected = json!({"reason": "exited", "evidence": "process_exit", "goes_on": true,
        "at": record["at"]});
    at.says(&expected);
}

/// Event: the person stops the agent while a try waits for its session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_stop_during_a_try_is_that_persons_stop() {
    let mut at = stopped_at(Bound::Share, 15_000, false).await;
    let starts = ends_at_its_start(&at.core, Some(1));
    at.reset_passes().await;
    wait("the try", || {
        (starts.lock().unwrap().len() == 1).then_some(())
    })
    .await;
    let order = json!({"role_id": at.worker.started["role"]["id"], "expect_generation": 2,
        "grace_ms": 0});
    ok(&at.owner.mutation("agent.stop", order, Uuid::now_v7()).await);
    wait("the person's stop", || {
        (at.worker.work.ended(&at.core)["reason"] == "stopped_by_person").then_some(())
    })
    .await;
    two_looks(&at.core).await;
    let record = at.worker.work.ended(&at.core);
    assert_eq!(record["reason"], "stopped_by_person", "{record}");
    assert_eq!(record["goes_on"], Value::Null, "{record}");
}

/// Event: all three tries fail, and the recovery gives up.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_that_gives_up_says_the_stop_and_promises_nothing() {
    let mut at = stopped_at(Bound::Share, 5000, false).await;
    ends_at_its_start(&at.core, None);
    at.reset_passes().await;
    for tries in 1..3 {
        wait("the try that failed", || {
            (written_off(&at.core) == tries).then_some(())
        })
        .await;
        under_lock(&at.core, || looks_again(&at.core));
    }
    ends_for_its_tries(&at.core).await;
    at.says(&at.without(&["until", "goes_on"]));
}

/// Event: a try fails, and the client's program is gone before the next one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_that_gives_up_without_a_client_says_the_stop() {
    let mut at = stopped_at(Bound::Share, 5000, false).await;
    ends_at_its_start(&at.core, None);
    at.reset_passes_and_a_try_fails().await;
    let (program, aside) = client(&at.core);
    at.core.machine.move_program(&program, &aside);
    under_lock(&at.core, || looks_again(&at.core));
    let over = "recovery_episodes WHERE closed_at IS NOT NULL";
    wait("the end of the recovery", || {
        (counted_rows(&at.core, over) == 1).then_some(())
    })
    .await;
    two_looks(&at.core).await;
    at.says(&at.without(&["until", "goes_on"]));
}

/// Event: a try fails after the reset, and then both accounts are full until a later one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_time_learnt_after_a_failed_try_follows_into_the_record() {
    let mut at = stopped_at(Bound::Share, 5000, false).await;
    ends_at_its_start(&at.core, None);
    at.reset_passes_and_a_try_fails().await;
    let next = now() + 30 * MINUTE;
    under_lock(&at.core, || {
        at.pair.first.reading(&at.core, 100, next);
        looks_again(&at.core);
    });
    let mut record = at.record.clone();
    record["until"] = json!(timestamp(next));
    wait("the next reset", || {
        (at.worker.work.ended(&at.core) == record).then_some(())
    })
    .await;
    two_looks(&at.core).await;
    at.says(&record);
}

/// Event: the project is paused while the agent waits for its reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_that_waits_on_a_paused_project_keeps_the_record() {
    let mut at = stopped_at(Bound::Share, 5000, false).await;
    at.core.pause_project(&at.pair.project);
    at.reset_passes().await;
    wait("the wait for the pause", || {
        (waiting(&at.core).1.as_deref() == Some("project_paused")).then_some(())
    })
    .await;
    two_looks(&at.core).await;
    at.says(&at.record);
    assert_no_launch(&at.core);
}

/// Event: the person takes the account out of the project's plan. No recovery follows that stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_whose_account_left_the_plan_is_not_tried() {
    let mut core = one_try_at_a_time(5000);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
    plan(&core, &pair.project, &[(&pair.second, None)], &[], false);
    check_gates(&core, &pair.project);
    stopped(&core, &worker.terminal).await;
    wait("the notice", || {
        (!worker.work.told(&core).is_empty()).then_some(())
    })
    .await;
    two_looks(&core).await;
    let record = worker.work.ended(&core);
    assert_eq!(record["reason"], "account_removed", "{record}");
    core.restart();
    two_looks(&core).await;
    says(&core, &worker.work, &record);
    assert_eq!(counted_rows(&core, "recovery_episodes"), 0);
    assert_no_launch(&core);
}

/// Event: the account is taken out of the plan while the agent waits at its share of it, and the try
/// on the other account fails. The reset of the removed account brings nothing back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_after_the_account_left_the_plan_names_no_time_of_it() {
    let at = stopped_at(Bound::Share, 5000, false).await;
    ends_at_its_start(&at.core, None);
    plan(
        &at.core,
        &at.pair.project,
        &[(&at.pair.second, None)],
        &[],
        true,
    );
    under_lock(&at.core, || {
        let later = now() + 300 * MINUTE;
        at.pair.second.reading(&at.core, 20, later);
        looks_again(&at.core);
    });
    written_off_once(&at.core).await;
    at.says(&at.without(&["until"]));
}

/// Event: the task is written to while a try waits for its session, more often than one page of its
/// journal holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_try_says_its_stop_again_behind_a_page_of_newer_rows() {
    let mut at = stopped_at(Bound::Share, 15_000, false).await;
    let starts = ends_at_its_start(&at.core, Some(1));
    at.reset_passes().await;
    wait("the try", || {
        (starts.lock().unwrap().len() == 1).then_some(())
    })
    .await;
    for n in 0..100 {
        let change = json!({"task_id": at.worker.work.task, "title": format!("Title {n}")});
        ok(&at
            .owner
            .mutation("task.update", change, Uuid::now_v7())
            .await);
    }
    assert_eq!(written_off(&at.core), 0, "the try still waits");
    at.core.restart();
    written_off_once(&at.core).await;
    at.says(&at.without(&["until"]));
}

/// Event: a try on the other account fails, then the account that the move left signs out and the
/// other one fills up. Read while the recovery waits for that sign-in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovery_that_waits_for_a_sign_in_after_a_failed_try_promises_nothing() {
    let core = one_try_at_a_time(5000);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let worker = Worker::idle(&core, &mut owner, &pair).await;
    recovers_after_a_reset(&mut owner, &worker.started["role"]["id"]).await;
    can_be_asked(&pair.first);
    can_be_asked(&pair.second);
    let reset = far_reset();
    under_lock(&core, || pair.first.reading(&core, 60, reset));
    let share = [(&pair.first, Some(50)), (&pair.second, None)];
    let ends = (NoStart::ClientEnds, reset);
    let check = fails_the_start(&core, &pair, &worker.terminal, &share, ends, || {
        ends_at_its_start(&core, None);
    });
    check.join().unwrap();
    written_off_once(&core).await;
    under_lock(&core, || {
        let out = "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_out'),
                   updated_at = ?1 WHERE id = ?2";
        let out = core.db().execute(out, params![now(), pair.first.id]);
        assert_eq!(out.unwrap(), 1);
        pair.second.reading(&core, 100, now() + 300 * MINUTE);
        looks_again(&core);
    });
    wait("the wait for the sign-in", || {
        (waiting(&core).1.as_deref() == Some("sign_in")).then_some(())
    })
    .await;
    two_looks(&core).await;
    let record = worker.work.ended(&core);
    assert_eq!(record["reason"], "gate_stop", "{record}");
    assert!(record.get("until").is_none(), "{record}");
    assert_eq!(record["goes_on"], Value::Null, "{record}");
    // The person has to sign in before any start, and the role says that.
    let listed = owner
        .req("role.list", json!({"project_id": pair.project}))
        .await;
    let roles = ok(&listed)["roles"].as_array().unwrap();
    let id = &worker.started["role"]["id"];
    let role = roles.iter().find(|role| role["id"] == *id).unwrap();
    assert_eq!(role["recovery"]["waiting"], "sign_in", "{role}");
    assert_eq!(record.get("try_failed"), None, "{record}");
    under_lock(&core, || {
        let back = "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_in'),
                    updated_at = ?1 WHERE id = ?2";
        let back = core.db().execute(back, params![now(), pair.first.id]);
        assert_eq!(back.unwrap(), 1);
        looks_again(&core);
    });
    // The wait after the sign-in has a time to come, so the record promises the agent again.
    wait("the wait for a time again", || {
        let record = worker.work.ended(&core);
        (record["goes_on"] == true && record.get("until").is_some()).then_some(())
    })
    .await;
}

/// Events: the three tries on the second account fail before the first one resets. The try that is
/// kept belongs to that reset: the row names the first account and that time, and the task and the
/// notice of the stop name the same time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_try_kept_for_a_reset_is_named_alike_by_row_task_and_notice() {
    let (core, pair, worker, reset, _) = tries_spent_on_the_second_account().await;
    wait("the kept wait", || {
        (waiting(&core).2 == Some(reset)).then_some(())
    })
    .await;
    let mut owner = core.owner().await;

    let listed = owner
        .req("role.list", json!({"project_id": pair.project}))
        .await;
    let roles = ok(&listed)["roles"].as_array().unwrap();
    let id = &worker.started["role"]["id"];
    let role = roles.iter().find(|role| role["id"] == *id).unwrap();
    let row = &role["recovery"];
    assert_eq!(row["reset_at"], json!(timestamp(reset)), "{row}");
    assert_eq!(row["reset_account_id"], json!(pair.first.id), "{row}");

    let asked = json!({"task": {"task_id": worker.work.task}});
    let read = owner.req("task.get", asked).await;
    let assignments = ok(&read)["task"]["assignments"].as_array().unwrap();
    let work = assignments.iter().find(|one| one["purpose"] == "work");
    let ended = &work.unwrap()["worker_ended"];
    assert_eq!(ended["until"], row["reset_at"], "{ended}");
    // The tries ran on the second account, so the task names the first one, as the row does.
    assert_eq!(
        ended["until_account_id"], row["reset_account_id"],
        "{ended}"
    );

    let (_, at) = recorded(&core, &worker.work);
    let what = format!("{SHARE} It goes on by itself after the reset.");
    let notice = worker.work.notice("worker", &what, at, Some(reset), at);
    let told = worker.work.told(&core);
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0].1, notice);
}
