//! ADE-1061 uses a dated account answer when there is one and a checked move after 30 minutes
//! when the interrupted Claude turn still has no reset time.
use super::*;

async fn stop_without_date(core: &Core, role: &mut Role, prompt: &str) {
    stops(core, role, prompt, |_| {}).await;
    wait("Claude stays at the undated limit", || {
        (role.state(core) == "at_limit").then_some(())
    })
    .await;
    let state = adapter(core, &role.terminal).unwrap();
    assert!(state["binding"]["limit"]["resets_at"].is_null());
    assert!(state["limit_stop"]["read_at"].is_null());
}

/// Age the recorded stop and the binding together. The account is still full, but its answer
/// supplies no reset date and cannot accidentally turn this into the dated move.
fn age_undated_stop(core: &Core, pair: &Pair, role: &Role, minutes: i64) {
    let since = now() - minutes * MINUTE;
    let generation = role.terminal["generation"].as_i64().unwrap();
    under_lock(core, || {
        let aged = core
            .db()
            .execute(
                "UPDATE generations
                 SET launch = json_set(launch, '$.adapter.limit_stop.at', ?2,
                     '$.adapter.binding.state_since', ?3)
                 WHERE terminal_id = ?1 AND n = ?4
                   AND json_type(launch, '$.adapter.limit_stop') = 'object'",
                params![
                    role.terminal["id"].as_str(),
                    since,
                    timestamp(since),
                    generation
                ],
            )
            .unwrap();
        assert_eq!(aged, 1);
        let read_at = now();
        pair.first.reading_at(core, 100, in_an_hour(), read_at);
        let without_reset = core
            .db()
            .execute(
                "UPDATE account_readings
                 SET reading = json_remove(reading, '$.windows[0].resets_at')
                 WHERE account_id = ?1",
                [&pair.first.id],
            )
            .unwrap();
        assert_eq!(without_reset, 1);
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undated_cut_moves_to_a_checked_successor_after_thirty_minutes() {
    let core = looks_often("");
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, target, packs) = setup(&core, &mut owner).await;
    stop_without_date(&core, &mut role, "unknown-reset").await;

    age_undated_stop(&core, &pair, &role, 29);
    two_looks(&core).await;
    stays_where_it_is(&core, &role);
    assert_eq!(packs.load(Ordering::Acquire), 0);
    assert!(launches.try_recv().is_err());

    age_undated_stop(&core, &pair, &role, 30);
    let successor = wait("the checked Codex start at thirty minutes", || {
        launches.try_recv().ok()
    })
    .await;
    assert_eq!(
        successor.env.get(OsStr::new("CODEX_HOME")),
        Some(target.home.as_os_str())
    );
    assert_model(&successor, MODEL);
    assert_ne!(successor.session, role.launch.session);
    let pack: String = core
        .db()
        .query_row(
            "SELECT pack_dir FROM role_handovers WHERE role_id = ?1 AND from_generation = 1",
            [role.id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    let note = fs::read_to_string(Path::new(&pack).join("handover.md")).unwrap();
    assert!(note.contains("The usage limit cut this turn short."));
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undated_cut_still_requires_a_proved_payer_at_thirty_minutes() {
    let core = looks_often("");
    let payer_reads = Arc::new(AtomicUsize::new(0));
    let launches = fake_codex_with_probe(&core, {
        let payer_reads = payer_reads.clone();
        move |ctx| {
            if ctx
                .environment()
                .get(OsStr::new("CODEX_HOME"))
                .is_some_and(|home| Path::new(home).join(SIGNED_IN_WITH).is_file())
            {
                payer_reads.fetch_add(1, Ordering::AcqRel);
            }
        }
    });
    let mut owner = core.owner().await;
    let (pair, mut role, target, packs) = setup(&core, &mut owner).await;
    fs::write(target.home.join(SIGNED_IN_WITH), ANOTHER_PROVIDER).unwrap();
    stop_without_date(&core, &mut role, "unverified-payer").await;
    let before = payer_reads.load(Ordering::Acquire);
    age_undated_stop(&core, &pair, &role, 30);

    // The undated handover only checks other programs. A second Claude account uses the ordinary move.
    assert_refusal(
        &core,
        &role,
        &packs,
        &launches,
        &[(&target.id, "billing_route_unknown")],
    )
    .await;
    assert!(payer_reads.load(Ordering::Acquire) > before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undated_cut_still_refuses_extra_charges_at_thirty_minutes() {
    for overage in ["unknown", "possible"] {
        let core = looks_often("");
        let launches = fake_codex(&core);
        let mut owner = core.owner().await;
        let (pair, mut role, target, packs) = setup(&core, &mut owner).await;
        ok(&owner
            .req(
                "account.update",
                json!({"account_id": target.id, "overage": overage}),
            )
            .await);
        stop_without_date(&core, &mut role, "extra-charges").await;
        age_undated_stop(&core, &pair, &role, 30);
        assert_refusal(&core, &role, &packs, &launches, &[(&target.id, "metered")]).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turning_off_the_plan_holds_an_undated_cut_after_thirty_minutes() {
    let core = looks_often("");
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, target, packs) = setup(&core, &mut owner).await;
    stop_without_date(&core, &mut role, "no-automatic-move").await;

    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&target, None), (&pair.second, None)],
        &[],
        false,
    );
    age_undated_stop(&core, &pair, &role, 30);
    two_looks(&core).await;
    stays_where_it_is(&core, &role);
    assert_eq!(packs.load(Ordering::Acquire), 0);
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plain_429_continues_the_same_session_once_after_a_fresh_room_answer() {
    let core = looks_often("");
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, _, packs) = setup(&core, &mut owner).await;
    allow(&mut owner, &role, "ade", &["reset"], 0).await;
    five_hour(&core, &pair.first, (20, in_an_hour()), now() - MINUTE);
    stop_without_date(&core, &mut role, "short-429").await;
    two_looks(&core).await;
    stays_where_it_is(&core, &role);
    assert_no_launch(&core);

    answers_with_room(&core, &pair).await;
    let resumed = last_launch(&core);
    assert_resume(&resumed, &pair.first, &role.launch);
    role.terminal["generation"] = json!(2);
    role.peer = verified_claude(&core, &role.terminal, &resumed, true).await;
    role.launch = resumed;

    stop_without_date(&core, &mut role, "short-429-again").await;
    five_hour(&core, &pair.first, (20, in_an_hour()), now());
    two_looks(&core).await;
    core.service().pty.age_reset_proofs(MINUTE + 1000);
    two_looks(&core).await;
    assert!(terminal_generation(&core, &role.terminal, 2).is_some());
    assert_eq!(role.state(&core), "at_limit");
    assert_no_launch(&core);
    assert_eq!(packs.load(Ordering::Acquire), 0);
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pre_stop_quota_request_cannot_supply_a_reset_to_an_undated_stop() {
    let core = looks_often("");
    let launches = fake_codex(&core);
    let mut owner = core.owner().await;
    let (pair, mut role, _, packs) = setup(&core, &mut owner).await;
    plan(
        &core,
        &pair.project,
        &[(&pair.first, None), (&pair.second, None)],
        &[],
        false,
    );
    stop_without_date(&core, &mut role, "late-quota-reply").await;
    let stopped_at = limit_stop(&core, &role)["at"].as_i64().unwrap();
    let stale_reset = in_an_hour();

    // The sample and its storage time are both later than the stop. Only its request predates it.
    under_lock(&core, || {
        pair.first
            .reading_at(&core, 100, stale_reset, now().max(stopped_at + 1));
        let saved = core
            .db()
            .execute(
                "UPDATE account_readings SET reading = json_set(reading, '$.asked_at', ?2)
                 WHERE account_id = ?1",
                params![pair.first.id, stopped_at - 1000],
            )
            .unwrap();
        assert_eq!(saved, 1);
    });
    two_looks(&core).await;
    assert_eq!(
        awaited(&core, &role),
        None,
        "the old request supplied a reset"
    );
    assert!(shown_cut_reset(&mut owner, &pair, &role).await.is_null());
    stays_where_it_is(&core, &role);
    assert_eq!(packs.load(Ordering::Acquire), 0);
    assert!(launches.try_recv().is_err());

    let fresh_reset = stale_reset + MINUTE;
    five_hour(
        &core,
        &pair.first,
        (100, fresh_reset),
        now().max(stopped_at + 1),
    );
    wait("the reset from the post-stop question", || {
        (awaited(&core, &role) == Some((fresh_reset, false))).then_some(())
    })
    .await;
}
