//! The letter uses the decision that stopped the worker.
use super::*;
use crate::ipc::control::tests::account_plan::paid_sign_in::trust_hooks;

const KEY: &str = "The agent did not move to another account: Claude Code runs on an API key \
    there, and the key would pay. Only the person can start it there.";
const POSSIBLE: &str = "Extra charges beyond the subscription are possible here.";
const UNCHECKED: &str = "Nobody has checked whether this account can charge extra after the limit.";

async fn only_account(at_prompt: bool, another_project: bool) {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account =
        Account::register(&core, &mut owner, "only", AccountClient::ClaudeCode, false).await;
    account.reading(&core, 20, now() + 60 * MINUTE);
    plan(&core, &project, &[(&account, None)], &[], true);
    if another_project {
        let other = core.project("other-project");
        let spare = Account::register(
            &core,
            &mut owner,
            "elsewhere",
            AccountClient::ClaudeCode,
            false,
        )
        .await;
        spare.reading(&core, 20, now() + 60 * MINUTE);
        plan(&core, &other, &[(&spare, None)], &[], true);
    }
    let (seat, launch) = core
        .launch(&mut owner, &project, &account.id, "lead", "lead")
        .await;
    let mut lead = Lead::of(&core, &project, &seat, &launch).await;
    let (started, launch) = core
        .launch(&mut owner, &project, &account.id, "worker", "worker")
        .await;
    let work = lead.gives(&started).await;
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    if at_prompt {
        reach_limit_at_prompt(&core, &account, terminal, &launch, &mut peer).await;
    } else {
        idle(&core, &mut peer, terminal, &launch).await;
        account.reading(&core, 100, now() + 60 * MINUTE);
        check_gates(&core, &project);
    }
    stopped(&core, terminal).await;
    let record = letter(&core, &work, USED_UP).await;
    assert_eq!(record["wait"].is_string(), at_prompt, "{record}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_letter_at_turn_end_knows_the_project_has_only_one_account() {
    only_account(false, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_letter_at_the_prompt_knows_the_project_has_only_one_account() {
    only_account(true, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_letter_at_the_prompt_does_not_count_another_projects_account() {
    only_account(true, true).await;
}

async fn mixed_programs(at_prompt: bool, legacy: bool, with_key: bool) {
    let core = looks_often("reading_min_interval_ms = 1\n");
    let codex_launches = fake_codex_with(&core, |_, _| {}, |_, _| {});
    let mut owner = core.owner().await;
    let project = core.project("team");
    let first =
        Account::register(&core, &mut owner, "first", AccountClient::ClaudeCode, false).await;
    let key = if with_key {
        Some(Account::register(&core, &mut owner, "key", AccountClient::ClaudeCode, false).await)
    } else {
        None
    };
    let codex = Account::create_codex(&mut owner, "codex").await;
    codex.catalogue(&["gpt-6.2-sol"]);
    let reset = now() + 60 * MINUTE;
    let accounts = [&first].into_iter().chain(key.iter()).chain([&codex]);
    let primary: Vec<_> = accounts
        .map(|account| {
            account.reading(&core, 20, reset);
            (account, None)
        })
        .collect();
    plan(&core, &project, &primary, &[], true);
    let giver = key.as_ref().unwrap_or(&first);
    let (seat, launch) = core
        .launch(&mut owner, &project, &giver.id, "lead", "lead")
        .await;
    let mut lead = Lead::of(&core, &project, &seat, &launch).await;
    let role = if legacy { "worker" } else { "pm" };
    let (started, launch) = core
        .launch(&mut owner, &project, &first.id, role, role)
        .await;
    let work = lead.gives(&started).await;
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    if legacy {
        under_lock(&core, || {
            let sql =
                "UPDATE project_account_settings SET plan_mode = 'legacy' WHERE project_id = ?1";
            let db = core.db();
            assert_eq!(db.execute(sql, [&project]).unwrap(), 1);
            let billing = "UPDATE accounts SET kind = 'api_key', overage = 'none' WHERE id = ?1";
            assert_eq!(db.execute(billing, [&giver.id]).unwrap(), 1);
        });
    } else if let Some(key) = &key {
        fs::write(key.home.join("auth-method"), "api_key").unwrap();
        core.service().accounts.proofs.age(MINUTE);
    }
    if at_prompt {
        reach_limit_at_prompt(&core, &first, terminal, &launch, &mut peer).await;
    } else {
        idle(&core, &mut peer, terminal, &launch).await;
        first.reading(&core, 100, reset);
        check_gates(&core, &project);
    }
    if !legacy {
        stopped(&core, terminal).await;
    }
    let record = letter(&core, &work, if with_key { KEY } else { USED_UP }).await;
    assert_eq!(record["wait"].is_string(), at_prompt, "{record}");
    assert!(codex_launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mixed_plan_stop_letter_names_the_claude_key_at_turn_end() {
    mixed_programs(false, false, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mixed_plan_stop_letter_names_the_claude_key_at_the_prompt() {
    mixed_programs(true, false, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mixed_plan_stop_letter_has_no_spare_when_only_codex_is_left() {
    mixed_programs(false, false, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mixed_legacy_list_stop_letter_names_the_claude_key() {
    mixed_programs(true, true, true).await;
}

async fn paused_with_a_spare(at_prompt: bool) {
    let core = looks_often("");
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account =
        Account::register(&core, &mut owner, "first", AccountClient::ClaudeCode, false).await;
    let spare =
        Account::register(&core, &mut owner, "spare", AccountClient::ClaudeCode, false).await;
    for account in [&account, &spare] {
        account.reading(&core, 20, now() + 60 * MINUTE);
    }
    plan(
        &core,
        &project,
        &[(&account, None), (&spare, None)],
        &[],
        true,
    );
    let (seat, launch) = core
        .launch(&mut owner, &project, &account.id, "lead", "lead")
        .await;
    let mut lead = Lead::of(&core, &project, &seat, &launch).await;
    let (started, launch) = core
        .launch(&mut owner, &project, &account.id, "worker", "worker")
        .await;
    let work = lead.gives(&started).await;
    let terminal = &started["terminal"];
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    core.pause_project(&project);
    if at_prompt {
        reach_limit_at_prompt(&core, &account, terminal, &launch, &mut peer).await;
    } else {
        idle(&core, &mut peer, terminal, &launch).await;
        account.reading(&core, 100, now() + 60 * MINUTE);
        check_gates(&core, &project);
    }
    stopped(&core, terminal).await;
    letter(
        &core,
        &work,
        "Its usage limit is used up. The reason why no other account took it is not known.",
    )
    .await;
    assert!(!work.told(&core)[0].1.contains(USED_UP));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_letter_at_turn_end_on_a_paused_project_does_not_claim_no_room() {
    paused_with_a_spare(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_letter_at_the_prompt_on_a_paused_project_does_not_claim_no_room() {
    paused_with_a_spare(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_wait_keeps_billing_out_of_its_skipped_list() {
    use crate::{
        store::{MoveCoverage, MoveLetter, MoveSkipBilling},
        wire::accounts::AccountMoveBlocked,
    };

    let core = looks_often("");
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (started, _) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let at = now();
    let skipped = json!([{"account_id": pair.second.id, "reason": "metered"}]);
    let block: AccountMoveBlocked = serde_json::from_value(json!({
        "block_id": Uuid::now_v7(), "terminal_id": started["terminal"]["id"],
        "role_id": started["role"]["id"], "client": "claude_code", "from_account_id": pair.first.id,
        "evidence": {"signal": "slowed", "detail": "fixture", "reading": null},
        "skipped": skipped, "created_at": timestamp(at),
    }))
    .unwrap();
    let letter = MoveLetter {
        coverage: Some(MoveCoverage::Weighed),
        billing: [(pair.second.id, MoveSkipBilling::UncheckedOverage)].into(),
    };
    let shared = store(&core);
    let db = shared.lock().unwrap();
    db.record_move_block_with_letter(&block, block.role_id.as_deref().unwrap(), at, &letter)
        .unwrap();
    let raw: String = core
        .db()
        .query_row(
            "SELECT skipped FROM account_move_blocks WHERE block_id = ?1",
            [&block.block_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&raw).unwrap(), skipped);
    let (saved, facts) = db.move_block_for_letter(&block.block_id).unwrap().unwrap();
    assert_eq!(serde_json::to_value(&saved).unwrap()["skipped"], skipped);
    assert!(matches!(facts.coverage, Some(MoveCoverage::Weighed)));
    assert_eq!(facts.billing, letter.billing);
}

async fn reach_limit_at_prompt(
    core: &Core,
    account: &Account,
    terminal: &Value,
    launch: &Launch,
    peer: &mut Client,
) {
    let session = &launch.session;
    let cut = json!({"hook_event_name": "StopFailure", "error": "rate_limit",
        "session_id": session});
    hook(peer, terminal, "StopFailure", cut).await;
    let reset = now() / 1000 + 3600;
    let shown = json!({"session_id": session, "prompt_id": "fixture-limit",
        "rate_limits": {"five_hour": {"used_percentage": 100, "resets_at": reset}}});
    peer.send(&json!({"t": "ntf", "op": "adapter.report", "args": {
        "terminal_id": terminal["id"], "generation": terminal["generation"],
        "source": "claude_statusline", "event": null, "payload": shown,
        "truncated": false, "payload_bytes": shown.to_string().len()
    }}))
    .await;
    wait("the client's full reading", || {
        let query = "SELECT max(json_extract(value, '$.used_percent'))
                     FROM account_readings, json_each(reading, '$.windows') WHERE account_id = ?1";
        let used: Option<f64> = core
            .db()
            .query_row(query, [&account.id], |row| row.get(0))
            .unwrap();
        used.filter(|used| *used >= 100.0)
    })
    .await;
    // Keep the reading gate from stopping the agent before the prompt gets its try.
    account.reading(core, 20, reset * 1000);
    report_idle(peer, terminal, launch).await;
}

async fn letter(core: &Core, work: &Work, reason: &str) -> Value {
    wait("the task's stop letter", || {
        (!work.told(core).is_empty()).then_some(())
    })
    .await;
    let record = work.ended(core);
    assert_eq!(record["reason"], "no_account", "{record}");
    assert_eq!(record["goes_on"], Value::Null, "{record}");
    let told = work.told(core);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].1.contains(reason),
        "expected {reason:?} in {told:?}"
    );
    assert_no_launch(core);
    record
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_stop_letter_names_the_spares_unapproved_hooks() {
    let core = looks_often("");
    let launches = fake_codex_at_version(&core, "0.180.0", |_, _| {}, |_, _| {});
    core.service().pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "codex-own").await;
    let spare = Account::create_codex(&mut owner, "codex-spare").await;
    for account in [&account, &spare] {
        account.catalogue(&["gpt-6.2-sol"]);
        account.reading(&core, 20, now() + 60 * MINUTE);
    }
    trust_hooks(&core, &account);
    let spare_record = store(&core)
        .lock()
        .unwrap()
        .account(&spare.id)
        .unwrap()
        .unwrap();
    assert!(
        core.service().codex_needs_person(&spare_record),
        "the spare must need a person to approve Codex's hooks"
    );
    let claude = core.account(&mut owner).await;
    let (seat, launch) = core
        .launch(&mut owner, &project, &claude, "lead", "lead")
        .await;
    let mut lead = Lead::of(&core, &project, &seat, &launch).await;
    plan(
        &core,
        &project,
        &[(&account, None), (&spare, None)],
        &[],
        true,
    );
    let started = start_codex(&mut owner, &project, &account, "worker").await;
    let terminal = &started["terminal"];
    let launch = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&account, &launch);
    prove_codex(&core, terminal, &launch, false).await;
    let work = lead.gives(&started).await;
    let turn = codex_notify(&mut owner, terminal, &launch.session).await;
    assert_eq!(turn["met"][0]["condition"], "turn_ended", "{turn}");
    account.reading(&core, 100, now() + 60 * MINUTE);
    check_gates(&core, &project);
    stopped(&core, terminal).await;
    let reason = "Codex has not approved adehq's hooks in this account.";
    let record = letter(&core, &work, reason).await;
    assert!(record["wait"].is_null(), "{record}");
    assert!(launches.try_recv().is_err());
}

async fn legacy_prompt(kind: &str, overage: &str, reason: &str) {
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
    under_lock(&core, || {
        let db = core.db();
        let legacy =
            "UPDATE project_account_settings SET plan_mode = 'legacy' WHERE project_id = ?1";
        assert_eq!(db.execute(legacy, [&pair.project]).unwrap(), 1);
        let billing = "UPDATE accounts SET kind = ?2, overage = ?3 WHERE id = ?1";
        assert_eq!(
            db.execute(billing, params![pair.second.id, kind, overage])
                .unwrap(),
            1
        );
    });
    reach_limit_at_prompt(&core, &pair.first, terminal, &launch, &mut peer).await;
    let record = letter(&core, &work, reason).await;
    assert!(record["wait"].is_string(), "{record}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_legacy_prompt_stop_letter_names_the_key_on_its_spare() {
    legacy_prompt("api_key", "none", KEY).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_legacy_prompt_stop_letter_names_possible_extra_charges() {
    legacy_prompt("subscription", "possible", POSSIBLE).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_legacy_prompt_stop_letter_names_unchecked_extra_charges() {
    legacy_prompt("subscription", "unknown", UNCHECKED).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rolled_back_press_keeps_the_first_refusal_without_repeating_its_letter() {
    use crate::wire::session::{RestoreEntry, RestoreOutcome};

    let core = looks_often("move_confirm_ms = 1000\n");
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
    let id = terminal["id"].as_str().unwrap();
    let mut peer = verified_claude(&core, terminal, &launch, false).await;
    idle(&core, &mut peer, terminal, &launch).await;
    let reset = now() + 60 * MINUTE;
    let set_overage = |overage: &str| {
        under_lock(&core, || {
            let sql = "UPDATE accounts SET overage = ?2 WHERE id = ?1";
            assert_eq!(
                core.db()
                    .execute(sql, params![pair.second.id, overage])
                    .unwrap(),
                1
            );
        });
    };
    set_overage("possible");
    pair.first.reading(&core, 100, reset);
    check_gates(&core, &pair.project);
    stopped(&core, terminal).await;
    let before = letter(&core, &work, POSSIBLE).await;
    assert!(before["wait"].is_null(), "{before}");
    let first = work.told(&core);

    // This is the restore summary's move button for a stopped session. The previous
    // stop and its letter came from the gate, so there is no move block to reread.
    store(&core)
        .lock()
        .unwrap()
        .finish_restore(&[RestoreEntry {
            role_id: started["role"]["id"].as_str().unwrap().into(),
            project_id: pair.project.clone(),
            terminal_id: id.into(),
            generation: 1,
            title: "worker".into(),
            client: AccountClient::ClaudeCode,
            account_label: Some("first".into()),
            outcome: RestoreOutcome::WaitingLimit {
                resets_at: Some(timestamp(reset)),
            },
        }])
        .unwrap();
    set_overage("none");
    let args = json!({"terminal_id": id, "expect_generation": 1, "to_account_id": pair.second.id});
    let admitted = owner.mutation("account.move", args, Uuid::now_v7()).await;
    let move_id = ok(&admitted)["move"]["move_id"].as_str().unwrap();
    let target = last_launch(&core);
    assert_resume(&target, &pair.second, &launch);
    let outcome = wait("the unconfirmed target's rollback", || {
        core.db()
            .query_row(
                "SELECT outcome FROM account_moves WHERE move_id = ?1",
                [move_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .unwrap()
    })
    .await;
    assert_eq!(outcome, "rolled_back");
    let generations: i64 = core
        .db()
        .query_row(
            "SELECT count(*) FROM generations WHERE terminal_id = ?1 AND ended_at IS NOT NULL",
            [id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        generations, 2,
        "only the source and the refused target ended"
    );
    wait("the stop record after the failed press", || {
        let ended = work.ended(&core);
        (ended["reason"] == "no_account" && ended["at"] == before["at"]).then_some(())
    })
    .await;
    assert_no_launch(&core);
    assert_eq!(
        work.told(&core),
        first,
        "a rolled-back press changed the first refusal"
    );
}
