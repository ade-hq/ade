//! Invalidate the selected spare while the source is still alive, or just before launch.
use super::*;
use crate::ipc::control::tests::account_plan::paid_sign_in::trust_hooks;

#[derive(Clone, Copy, Debug)]
enum ChangeAtStop {
    Charges,
    Plan,
    Hold,
    Linked,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_balance_move_keeps_the_live_generation_if_the_spare_changes_before_stop() {
    for change in [
        ChangeAtStop::Charges,
        ChangeAtStop::Plan,
        ChangeAtStop::Hold,
        ChangeAtStop::Linked,
    ] {
        invalidate_spare(false, change, false).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_balance_handover_keeps_the_live_generation_if_the_spare_changes_before_stop() {
    for change in [
        ChangeAtStop::Charges,
        ChangeAtStop::Plan,
        ChangeAtStop::Hold,
        ChangeAtStop::Linked,
    ] {
        invalidate_spare(true, change, false).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_balance_move_or_handover_never_starts_on_a_paid_or_held_spare_after_stop() {
    for handover in [false, true] {
        for change in [ChangeAtStop::Charges, ChangeAtStop::Hold] {
            invalidate_spare(handover, change, true).await;
        }
    }
}

async fn invalidate_spare(handover: bool, change: ChangeAtStop, after_stop: bool) {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 50\nreading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let launches = fake_codex(&core);
    pack_git(&core, true);
    drop(core.owner().await);
    let features = [FEATURES, &["key_balance_wait"]].concat();
    let mut owner = core.hello(core.owner_pid, None, &features).await.0;
    let target = Account::create_codex(&mut owner, "Spare").await;
    target.catalogue(&["gpt-6.2-sol"]);
    target.reading(&core, 20, now() + 3_600_000);
    trust_hooks(&core, &target);
    let service = core.service();
    let park = |terminal: &Value| {
        let id = terminal["id"].as_str().unwrap();
        if after_stop {
            service.pty.park_restart_of(id)
        } else {
            service.pty.park_before_balance_stop_of(id)
        }
    };
    let (project, source, started, gate) = if handover {
        let pair = Pair::claude(&core, &mut owner, false).await;
        let mut session = Session::start(&core, &mut owner, &pair, true).await;
        let source = pair.first;
        let project = pair.project;
        codex_check::mark_handoff(&core, &source, session.terminal());
        plan(&core, &project, &[(&source, None)], &[&target], true);
        let gate = park(session.terminal());
        session
            .reports("UserPromptSubmit", json!({"prompt":"Review the change"}))
            .await;
        let prompt = wait("the admitted prompt", || {
            adapter(&core, session.terminal())?["last_prompt_submit"].as_i64()
        })
        .await;
        claude_balance::write_billing_record(&session, prompt, 400);
        session
            .reports("StopFailure", json!({"error":"billing_error"}))
            .await;
        (project, source, session.started, gate)
    } else {
        let project = core.project("codex-balance-stop");
        let source = Account::create_codex(&mut owner, "Exhausted").await;
        source.catalogue(&["gpt-6.2-sol"]);
        source.reading(&core, 20, now() + 3_600_000);
        let started = start_codex(&mut owner, &project, &source, "worker").await;
        let terminal = &started["terminal"];
        let launch = launches.recv_timeout(BOUND).unwrap();
        write_codex_rollout(&source, &launch);
        prove_codex(&core, terminal, &launch, false).await;
        mark_linked(&core, &source, terminal);
        codex_check::mark_handoff(&core, &source, terminal);
        plan(
            &core,
            &project,
            &[(&source, None), (&target, None)],
            &[],
            true,
        );
        let gate = park(terminal);
        let path = source.home.join(format!(
            "sessions/2026/12/18/rollout-2026-12-18T00-00-00-{}.jsonl",
            launch.session
        ));
        codex_check::close_turn(
            &core,
            terminal,
            &path,
            "task_complete",
            Value::Null,
            json!({"codex_error_info":"usage_limit_exceeded"}),
        )
        .await;
        (project, source, started, gate)
    };
    let terminal = &started["terminal"];
    let role = started["role"]["id"].as_str().unwrap();
    let held = gate.clone();
    let parked = tokio::task::spawn_blocking(move || held.parks_within(BOUND))
        .await
        .unwrap();
    if !parked {
        gate.open();
        panic!(
            "the chosen spare did not reach the stop boundary: {handover} {change:?} {after_stop}"
        );
    }
    let handle = service.store_handle().unwrap();
    match change {
        ChangeAtStop::Charges => {
            let result = owner
                .req(
                    "account.update",
                    json!({"account_id":target.id,"overage":"possible"}),
                )
                .await;
            assert_eq!(ok(&result)["account"]["overage"], "possible");
        }
        ChangeAtStop::Plan => plan(
            &core,
            &project,
            &[(&source, None), (&target, None)],
            &[],
            false,
        ),
        ChangeAtStop::Hold => holds::write_hold(&handle, &target.id, now() + 3_600_000),
        ChangeAtStop::Linked => {
            key_without_limit::mark_key_without_limit(&core, &target);
        }
    }
    gate.open();
    wait("the refused move or handover settles", || {
        let store = handle.lock().unwrap();
        (store.running_move(role).ok()?.is_none()
            && store.unfinished_handover(role).ok()?.is_none())
        .then_some(())
    })
    .await;
    if !after_stop {
        assert!(
            terminal_generation(&core, terminal, terminal["generation"].as_u64().unwrap())
                .is_some(),
            "the waiting agent must stay alive: handover={handover}, change={change:?}"
        );
    }
    let list = owner
        .req("terminal.list", json!({"project_id":project}))
        .await;
    let tab = ok(&list)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == terminal["id"])
        .unwrap();
    assert_eq!(tab["generation"], terminal["generation"]);
    assert_eq!(tab["key_balance_refusal"]["account_id"], source.id);
    if after_stop {
        assert_eq!(
            tab["state"], "exited",
            "the old generation ended, with its balance refusal still shown"
        );
    } else {
        assert_eq!(tab["waits"]["reason"], "key_balance");
    }
    assert!(
        launches.try_recv().is_err(),
        "the changed spare must never launch"
    );
    assert_no_launch(&core);
}
