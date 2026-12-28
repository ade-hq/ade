use std::{
    io::Write,
    sync::atomic::{AtomicUsize, Ordering},
};

use super::{super::super::extra_usage::store_program_no, *};

struct TargetQuota {
    used: usize,
    reset: Option<i64>,
}

struct Retry {
    core: Core,
    pair: Pair,
    target: Account,
    vendor: Arc<Vendor>,
    reply: Arc<Mutex<TargetQuota>>,
    questions: Arc<AtomicUsize>,
    quota_questions: Arc<AtomicUsize>,
    launches: mpsc::Receiver<Launch>,
    stopped: Vec<Value>,
    original_session: String,
    since: i64,
    first_look: i64,
}

impl Retry {
    async fn new(two_workers: bool) -> (Self, Client) {
        let mut core = Core::start_fixture(
            FakeContainment::Cgroup,
            "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
        );
        let vendor = with_readings(&mut core);
        let _ = pack_git(&core, true);
        let reply = Arc::new(Mutex::new(TargetQuota {
            used: 100,
            reset: None,
        }));
        let questions = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&questions);
        let quota_questions = Arc::new(AtomicUsize::new(0));
        let quota_counted = Arc::clone(&quota_questions);
        let answer = Arc::clone(&reply);
        let launches = fake_codex_with_limit_reply(
            &core,
            "0.177.0",
            move |_, method| {
                if matches!(method, "account/read" | "account/rateLimits/read") {
                    counted.fetch_add(1, Ordering::SeqCst);
                }
                if method == "account/rateLimits/read" {
                    quota_counted.fetch_add(1, Ordering::SeqCst);
                }
            },
            |_, _| {},
            move || {
                let quota = answer.lock().unwrap();
                json!({"rateLimits": {
                    "limitId":"codex",
                    "primary":{
                        "usedPercent":quota.used,
                        "windowDurationMins":300,
                        "resetsAt":quota.reset.map(|reset| reset / 1000)
                    },
                    "rateLimitReachedType": (quota.used == 100).then_some("primary"),
                    "credits":{"hasCredits":false,"unlimited":false,"balance":"0"}
                }})
            },
        );
        let service = core.service();
        service.pty.test_queue_turn_gates();
        let mut owner = core.owner().await;
        let pair = Pair::claude(&core, &mut owner, false).await;
        let target = Account::create_codex(&mut owner, "successor").await;
        target.catalogue(&["gpt-6.2-sol"]);
        store_program_no(&core, &target, now());
        plan(
            &core,
            &pair.project,
            &[(&pair.first, None), (&target, None)],
            &[],
            true,
        );
        vendor.says(100, now() + 60 * MINUTE);
        vendor.without_window_end.store(true, Ordering::SeqCst);
        service.notifications.test_capture(&service);
        let worker = limited_worker(&core, &mut owner, &pair, "worker").await;
        let revision = allow(&mut owner, &worker, "ade", &["reboot", "reset"], 0).await;
        let original_session = worker.launch.session;
        let mut stopped = vec![json!({
            "role":{"id":worker.id,"recovery":{"revision":revision}},
            "terminal":worker.terminal
        })];
        if two_workers {
            let worker = limited_worker(&core, &mut owner, &pair, "second").await;
            let revision = allow(&mut owner, &worker, "ade", &["reboot", "reset"], 0).await;
            stopped.push(json!({
                "role":{"id":worker.id,"recovery":{"revision":revision}},
                "terminal":worker.terminal
            }));
        }
        let timed = stops_for_account(&core, &pair.first);
        assert_eq!(timed.len(), stopped.len());
        let since = timed[0];
        let first_look = timed[timed.len() - 1] + HALF_HOUR;
        let scene = Self {
            core,
            pair,
            target,
            vendor,
            reply,
            questions,
            quota_questions,
            launches,
            stopped,
            original_session,
            since,
            first_look,
        };
        scene.target_quota(100, None);
        (scene, owner)
    }

    fn target_quota(&self, used: usize, reset: Option<i64>) {
        *self.reply.lock().unwrap() = TargetQuota { used, reset };
        under_lock(&self.core, || {
            self.target.reading(
                &self.core,
                used.try_into().unwrap(),
                reset.unwrap_or_else(|| now() + 60 * MINUTE),
            );
            if reset.is_none() {
                let changed = self
                    .core
                    .db()
                    .execute(
                        "UPDATE account_readings
                         SET reading = json_remove(reading, '$.windows[0].resets_at')
                         WHERE account_id = ?1",
                        [&self.target.id],
                    )
                    .unwrap();
                assert_eq!(changed, 1);
            }
        });
    }

    fn target_questions(&self) -> usize {
        self.questions.load(Ordering::SeqCst)
    }

    fn no_start(&self) {
        assert!(
            self.launches.try_recv().is_err(),
            "a successor already started"
        );
        assert_no_launch(&self.core);
    }

    async fn first_refusal(&self, reason: Option<&str>) {
        self.first_refusal_with_explanation(reason, None).await;
    }

    async fn first_refusal_with_explanation(
        &self,
        reason: Option<&str>,
        explanation: Option<&str>,
    ) {
        look(&self.core, self.first_look).await;
        for row in &self.stopped {
            let skip = wait("the target refusal at minute thirty", || {
                let skipped: String = self
                    .core
                    .db()
                    .query_row(
                        "SELECT skipped FROM account_move_blocks
                         WHERE terminal_id = ?1 AND cleared_at IS NULL
                         ORDER BY created_at DESC LIMIT 1",
                        [row["terminal"]["id"].as_str()],
                        |row| row.get(0),
                    )
                    .ok()?;
                let skipped: Value = serde_json::from_str(&skipped).unwrap();
                skipped
                    .as_array()?
                    .iter()
                    .find(|skip| skip["account_id"] == self.target.id)
                    .cloned()
            })
            .await;
            if let Some(reason) = reason {
                assert_eq!(skip["reason"], reason, "the refusal at minute thirty");
            } else {
                assert!(skip["reason"].is_string());
            }
            if let Some(explanation) = explanation {
                assert_eq!(skip["explanation"]["reason"], explanation);
            }
        }
        self.no_start();
    }

    async fn no_question_before(&self, at: i64) {
        let before = self.target_questions();
        look(&self.core, at).await;
        assert_eq!(
            self.target_questions(),
            before,
            "a look checked the target early"
        );
        self.no_start();
    }

    async fn start_at(&self, at: i64) {
        let drive = || {
            let service = self.core.service();
            tokio::task::spawn_blocking(move || {
                service.pty.test_look_at_undated_limits(&service, at);
            })
        };
        let first = drive();
        let concurrent = drive();
        let mut started = std::collections::BTreeSet::new();
        for _ in &self.stopped {
            let launch = wait("one checked successor launch for each stop", || {
                self.launches.try_recv().ok()
            })
            .await;
            assert_eq!(
                launch.env.get(OsStr::new("CODEX_HOME")),
                Some(self.target.home.as_os_str())
            );
            assert_ne!(launch.session, self.original_session);
            let id = launch
                .env
                .get(OsStr::new("ADE_TERMINAL_ID"))
                .and_then(OsStr::to_str)
                .unwrap();
            let row = self
                .stopped
                .iter()
                .find(|row| row["terminal"]["id"] == id)
                .expect("the launch belongs to an original stop");
            assert!(started.insert(id.to_owned()), "one stop started twice");
            let terminal = json!({
                "id":id,
                "generation":row["terminal"]["generation"].as_u64().unwrap() + 1
            });
            prove_codex(&self.core, &terminal, &launch, false).await;
            write_codex_rollout(&self.target, &launch);
            let path = self.target.home.join("sessions/2026/12/18").join(format!(
                "rollout-2026-12-18T00-00-00-{}.jsonl",
                launch.session
            ));
            let mut rollout = fs::OpenOptions::new().append(true).open(path).unwrap();
            let event = json!({
                "type":"event_msg", "timestamp":timestamp(now() + 1),
                "payload":{"type":"task_started","turn_id":"undated-successor"}
            });
            writeln!(rollout, "{event}").unwrap();
        }
        first.await.unwrap();
        concurrent.await.unwrap();
        for row in &self.stopped {
            wait("the cut successor proved work", || {
                finished_handover(&self.core, row)
            })
            .await;
        }
        look(&self.core, at + HALF_HOUR).await;
        self.no_start();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_undated_successor_takes_the_cut_once_at_the_next_half_hour() {
    let (scene, _owner) = Retry::new(true).await;
    let reads = usize::from(has_a_probe());
    let before = scene.vendor.asked_of(&scene.pair.first);
    scene.first_refusal(Some("reading_full")).await;
    assert_eq!(scene.vendor.asked_of(&scene.pair.first), before + reads);
    scene.target_quota(20, Some(now() + 60 * MINUTE));
    let next = scene.first_look + HALF_HOUR;
    scene.no_question_before(next - 1).await;
    scene.start_at(next).await;
    assert_eq!(scene.vendor.asked_of(&scene.pair.first), before + 2 * reads);
    assert_eq!(scene.core.service().notifications.test_shown().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_undated_successor_is_checked_again_when_it_answers() {
    let (scene, _owner) = Retry::new(false).await;
    let silent = scene.target.home.join(TELLS_NO_LIMITS);
    fs::write(&silent, "").unwrap();
    under_lock(&scene.core, || {
        scene
            .core
            .db()
            .execute(
                "DELETE FROM account_readings WHERE account_id = ?1",
                [&scene.target.id],
            )
            .unwrap();
    });
    let before = scene.target_questions();
    scene.first_refusal(None).await;
    assert!(
        scene.target_questions() > before,
        "the target was actually asked"
    );
    fs::remove_file(silent).unwrap();
    scene.target_quota(20, Some(now() + 60 * MINUTE));
    scene.start_at(scene.first_look + HALF_HOUR).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn source_room_at_the_retry_keeps_the_interrupted_session() {
    let (scene, _owner) = Retry::new(false).await;
    wait("the cut turn left no processes of its own", || {
        let state = adapter(&scene.core, &scene.stopped[0]["terminal"])?;
        (state["turn"]["end"]["processes"] == "nothing").then_some(())
    })
    .await;
    scene.first_refusal(Some("reading_full")).await;
    let before = scene.target_questions();
    scene.target_quota(20, Some(now() + 60 * MINUTE));
    scene
        .vendor
        .without_window_end
        .store(false, Ordering::SeqCst);
    scene.vendor.says(20, now() + 60 * MINUTE);
    five_hour(
        &scene.core,
        &scene.pair.first,
        (20, now() + 60 * MINUTE),
        now().max(scene.since + 1),
    );
    look(&scene.core, scene.first_look + HALF_HOUR).await;
    let service = scene.core.service();
    service.pty.look_at_limits(&service);
    service.pty.age_reset_proofs(MINUTE + 1);
    service.pty.look_at_limits(&service);
    let resumed = last_launch(&scene.core);
    assert_eq!(resumed.session, scene.original_session);
    assert_eq!(
        resumed.env.get(OsStr::new("CLAUDE_CONFIG_DIR")),
        Some(scene.pair.first.home.as_os_str())
    );
    assert!(
        resumed
            .args
            .windows(2)
            .any(|pair| pair[0] == "--resume" && pair[1] == scene.original_session)
    );
    let stopped = &scene.stopped[0]["terminal"];
    let terminal = json!({
        "id": stopped["id"],
        "generation": stopped["generation"].as_u64().unwrap() + 1
    });
    let _peer = verified_claude(&scene.core, &terminal, &resumed, true).await;
    look(&scene.core, scene.first_look + 2 * HALF_HOUR).await;
    assert_eq!(scene.target_questions(), before);
    scene.no_start();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undated_cut_waits_for_the_targets_named_reset() {
    let (scene, _owner) = Retry::new(false).await;
    let reset = (scene.since / 1000) * 1000 + 47 * MINUTE;
    scene.target_quota(100, Some(reset));
    scene.first_refusal(Some("reading_full")).await;
    scene.target_quota(20, Some(now() + 60 * MINUTE));
    scene.no_question_before(reset - 1).await;
    scene.start_at(reset).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_undated_cut_does_not_recheck_unchanged_billing() {
    for reason in ["billing_route_unknown", "metered"] {
        let (scene, mut owner) = Retry::new(false).await;
        scene.target_quota(20, Some(now() + 60 * MINUTE));
        let provider = scene.target.home.join(SIGNED_IN_WITH);
        if reason == "billing_route_unknown" {
            fs::write(&provider, "apiKey").unwrap();
        } else {
            ok(&owner
                .req(
                    "account.update",
                    json!({
                        "account_id":scene.target.id, "overage":"possible"
                    }),
                )
                .await);
        }
        scene.first_refusal(Some(reason)).await;
        let next = scene.first_look + HALF_HOUR;
        scene.no_question_before(next).await;
        if reason == "billing_route_unknown" {
            fs::remove_file(provider).unwrap();
            ok(&owner
                .req(
                    "account.check_sign_in",
                    json!({"account_id":scene.target.id}),
                )
                .await);
        } else {
            ok(&owner
                .req(
                    "account.update",
                    json!({
                        "account_id":scene.target.id, "overage":"none"
                    }),
                )
                .await);
            store_program_no(&scene.core, &scene.target, now());
        }
        scene.no_start();
        scene.no_question_before(next + HALF_HOUR - 1).await;
        scene.start_at(next + HALF_HOUR).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turning_off_the_plan_cancels_an_undated_cut_retry() {
    let (scene, _owner) = Retry::new(false).await;
    scene.first_refusal(Some("reading_full")).await;
    plan(
        &scene.core,
        &scene.pair.project,
        &[(&scene.pair.first, None), (&scene.target, None)],
        &[],
        false,
    );
    scene.target_quota(20, Some(now() + 60 * MINUTE));
    scene.no_question_before(scene.first_look + HALF_HOUR).await;
}

async fn set_reset_recovery(owner: &mut Client, worker: &Value, reboot: bool, reset: bool) {
    ok(&owner
        .req(
            "role.recovery.set",
            json!({"role_id":worker["role"]["id"], "on_reboot":reboot, "on_reset":reset,
                "on_crash":false, "authority":"ade",
                "expect_revision":worker["role"]["recovery"]["revision"]}),
        )
        .await);
}

fn assert_source_ended(scene: &Retry) {
    let terminal_id = scene.stopped[0]["terminal"]["id"].as_str().unwrap();
    let ended: (String, bool) = scene
        .core
        .db()
        .query_row(
            "SELECT t.state, g.ended_at IS NOT NULL FROM terminals t
             JOIN generations g ON g.terminal_id = t.id AND g.n = t.generation
             WHERE t.id = ?1",
            [terminal_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(
        matches!(ended.0.as_str(), "lost" | "exited") && ended.1,
        "the Claude process ended before the retry: {ended:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_next_undated_cut_look_survives_a_core_restart() {
    let (mut scene, mut owner) = Retry::new(false).await;
    set_reset_recovery(&mut owner, &scene.stopped[0], false, true).await;
    scene.first_refusal(Some("reading_full")).await;
    let shown = scene.core.service().notifications.test_shown().len();
    drop(owner);
    scene.core.restart();
    let _owner = scene.core.owner().await;
    assert_source_ended(&scene);
    assert_eq!(
        stops_for_account(&scene.core, &scene.pair.first),
        [scene.since]
    );
    let service = scene.core.service();
    service.notifications.test_capture(&service);
    drop(service);
    let next = scene.first_look + HALF_HOUR;
    scene.target_quota(20, Some(now() + 60 * MINUTE));
    scene.no_question_before(next - 1).await;
    scene.start_at(next).await;
    assert_eq!(
        shown + scene.core.service().notifications.test_shown().len(),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unanswered_undated_charges_are_asked_again_at_the_half_hour() {
    let (scene, mut owner) = Retry::new(false).await;
    scene.target_quota(20, Some(now() + 60 * MINUTE));
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":scene.target.id, "overage":"unknown", "codex_top_up":"off"}),
        )
        .await);
    under_lock(&scene.core, || {
        assert_eq!(
            scene
                .core
                .db()
                .execute(
                    "UPDATE accounts SET extra_charge_evidence =
                        json_remove(extra_charge_evidence, '$.program') WHERE id = ?1",
                    [&scene.target.id],
                )
                .unwrap(),
            1
        );
    });
    let answer = scene.target.home.join(CODEX_LIMIT_ANSWER);
    fs::write(
        &answer,
        json!({"rateLimits":{"limitId":"codex","primary":{
            "usedPercent":20,"windowDurationMins":300,"resetsAt":now()/1000+3600
        }}})
        .to_string(),
    )
    .unwrap();
    let before = scene.quota_questions.load(Ordering::SeqCst);
    scene.first_refusal(Some("metered")).await;
    assert!(
        scene.quota_questions.load(Ordering::SeqCst) > before,
        "the charge question was unanswered"
    );
    let next = scene.first_look + HALF_HOUR;
    scene.no_question_before(next - 1).await;
    scene.target_quota(20, Some(now() + 60 * MINUTE));
    fs::remove_file(answer).unwrap();
    let before_retry = scene.quota_questions.load(Ordering::SeqCst);
    scene.start_at(next).await;
    assert!(
        scene.quota_questions.load(Ordering::SeqCst) > before_retry,
        "the charge question was asked again at the due slot"
    );
    assert_eq!(scene.core.service().notifications.test_shown().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_the_local_paid_route_reopens_the_undated_cut() {
    let (scene, _owner) = Retry::new(false).await;
    scene.target_quota(20, Some(now() + 60 * MINUTE));
    let route = scene.target.home.join("config.toml");
    let original = match fs::read(&route) {
        Ok(original) => Some(original),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => panic!("the fixture's existing settings could not be read: {error}"),
    };
    fs::write(&route, "forced_login_method = 'api'\n").unwrap();
    let questions = scene.target_questions();
    // The settings force API login without naming a key. The explanation drives the row.
    scene
        .first_refusal_with_explanation(Some("unavailable"), Some("billing_route_unknown"))
        .await;
    assert_eq!(scene.target_questions(), questions);
    let next = scene.first_look + HALF_HOUR;
    scene.no_question_before(next).await;
    if let Some(original) = original {
        fs::write(route, original).unwrap();
    } else {
        fs::remove_file(route).unwrap();
    }
    scene.no_question_before(next + HALF_HOUR - 1).await;
    scene.start_at(next + HALF_HOUR).await;
    assert_eq!(scene.core.service().notifications.test_shown().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_target_keeps_the_half_hour_beside_a_later_named_reset() {
    let (mut scene, mut owner) = Retry::new(false).await;
    let late = now() + 180 * MINUTE;
    scene.target_quota(100, Some(late));
    let silent = Account::create_codex(&mut owner, "silent-successor").await;
    silent.catalogue(&["gpt-6.2-sol"]);
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":silent.id,"overage":"unknown","codex_top_up":"off"}),
        )
        .await);
    let first_answer = silent.home.join(CODEX_LIMIT_ANSWER);
    fs::write(
        &first_answer,
        json!({"rateLimits":{
            "limitId":"codex",
            "primary":{"usedPercent":20,"windowDurationMins":300,"resetsAt":now()/1000+3600},
            "credits":{"hasCredits":false,"unlimited":false,"balance":"0"}
        }})
        .to_string(),
    )
    .unwrap();
    let read = owner
        .req("account.read_limits", json!({"account_id":silent.id}))
        .await;
    assert_eq!(ok(&read)["reading"]["verdict"], "room");
    {
        let service = scene.core.service();
        let store = service.store_handle().unwrap();
        let account = store.lock().unwrap().account(&silent.id).unwrap().unwrap();
        assert_eq!(
            account.account.overage,
            crate::wire::accounts::AccountOverage::None
        );
        assert!(!service.extra_charges_need_reading(&account));
    }
    let no_quota = silent.home.join(TELLS_NO_LIMITS);
    fs::write(&no_quota, "").unwrap();
    fs::remove_file(first_answer).unwrap();
    under_lock(&scene.core, || {
        scene
            .core
            .db()
            .execute(
                "DELETE FROM account_readings WHERE account_id = ?1",
                [&silent.id],
            )
            .unwrap();
    });
    plan(
        &scene.core,
        &scene.pair.project,
        &[
            (&scene.pair.first, None),
            (&scene.target, None),
            (&silent, None),
        ],
        &[],
        true,
    );
    scene.first_refusal(Some("reading_full")).await;
    let skips: String = scene
        .core
        .db()
        .query_row(
            "SELECT skipped FROM account_move_blocks WHERE terminal_id = ?1 AND cleared_at IS NULL",
            [scene.stopped[0]["terminal"]["id"].as_str()],
            |row| row.get(0),
        )
        .unwrap();
    let skips: Vec<Value> = serde_json::from_str(&skips).unwrap();
    assert!(
        skips.iter().any(|skip| {
            skip["account_id"] == silent.id
                && skip["reason"] == "reading_unknown"
                && skip["explanation"].is_null()
        }),
        "the silent quota question explains the refusal: {skips:?}"
    );
    fs::remove_file(no_quota).unwrap();
    scene.target = silent;
    scene.target_quota(20, Some(late));
    let next = scene.first_look + HALF_HOUR;
    scene.no_question_before(next - 1).await;
    scene.start_at(next).await;
    assert_eq!(scene.core.service().notifications.test_shown().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_silent_target_with_independently_unknown_charges_still_shows_unchecked() {
    let (scene, mut owner) = Retry::new(false).await;
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":scene.target.id,"overage":"unknown","codex_top_up":"off"}),
        )
        .await);
    under_lock(&scene.core, || {
        assert_eq!(
            scene
                .core
                .db()
                .execute(
                    "UPDATE accounts SET extra_charge_evidence =
                        json_remove(extra_charge_evidence, '$.program') WHERE id = ?1",
                    [&scene.target.id],
                )
                .unwrap(),
            1
        );
        assert_eq!(
            scene
                .core
                .db()
                .execute(
                    "DELETE FROM account_readings WHERE account_id = ?1",
                    [&scene.target.id],
                )
                .unwrap(),
            1
        );
    });
    {
        let service = scene.core.service();
        let store = service.store_handle().unwrap();
        let row = store
            .lock()
            .unwrap()
            .account(&scene.target.id)
            .unwrap()
            .unwrap();
        assert_eq!(
            row.account.overage,
            crate::wire::accounts::AccountOverage::Unknown
        );
        assert!(service.extra_charges_need_reading(&row));
    }
    fs::write(scene.target.home.join(TELLS_NO_LIMITS), "").unwrap();
    let before = scene.quota_questions.load(Ordering::SeqCst);
    scene
        .first_refusal_with_explanation(Some("metered"), Some("unchecked_overage"))
        .await;
    assert!(
        scene.quota_questions.load(Ordering::SeqCst) > before,
        "the silent target was asked for quota"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_named_target_reset_checks_the_source_first_between_half_hours() {
    let (scene, _owner) = Retry::new(false).await;
    let reset = (scene.since / 1000) * 1000 + 47 * MINUTE;
    scene.target_quota(100, Some(reset));
    scene.first_refusal(Some("reading_full")).await;
    scene.target_quota(20, Some(now() + 60 * MINUTE));
    let reads = scene.vendor.asked_of(&scene.pair.first);
    let target_questions = scene.target_questions();
    scene.no_question_before(reset - 1).await;
    assert_eq!(scene.vendor.asked_of(&scene.pair.first), reads);
    if has_a_probe() {
        scene
            .vendor
            .without_window_end
            .store(false, Ordering::SeqCst);
        scene.vendor.says(20, now() + 60 * MINUTE);
        look(&scene.core, reset).await;
        assert_eq!(scene.vendor.asked_of(&scene.pair.first), reads + 1);
        assert!(stops_for_account(&scene.core, &scene.pair.first).is_empty());
        let claude = adapter(&scene.core, &scene.stopped[0]["terminal"]).unwrap();
        assert_eq!(claude["binding"]["session"]["id"], scene.original_session);
        assert_eq!(scene.target_questions(), target_questions);
        scene.no_start();
    } else {
        scene.start_at(reset).await;
        assert_eq!(scene.vendor.asked_of(&scene.pair.first), reads);
    }
}

async fn a_person_stops_the_undated_cut(restart: bool, recovery_on: bool) {
    let (mut scene, mut owner) = Retry::new(false).await;
    let worker = &scene.stopped[0];
    let terminal = &worker["terminal"];
    let role = &worker["role"];
    set_reset_recovery(&mut owner, worker, recovery_on, recovery_on).await;
    let due = if restart {
        look(&scene.core, scene.first_look).await;
        drop(owner);
        scene.core.restart();
        owner = scene.core.owner().await;
        assert_source_ended(&scene);
        scene
            .core
            .service()
            .notifications
            .test_capture(&scene.core.service());
        scene.first_look + HALF_HOUR
    } else {
        scene.first_look
    };
    assert_eq!(
        stops_for_account(&scene.core, &scene.pair.first),
        [scene.since]
    );
    let stopped = owner
        .mutation(
            "agent.stop",
            json!({"role_id":role["id"], "expect_generation":terminal["generation"], "grace_ms":0}),
            Uuid::now_v7(),
        )
        .await;
    if restart {
        assert_eq!(ok(&stopped)["outcome"], "already_exited");
    } else {
        assert_eq!(ok(&stopped)["terminal"]["state"], "exited");
    }
    let shared = scene.core.service().store_handle().unwrap();
    assert!(
        shared
            .lock()
            .unwrap()
            .recovery_mark(
                terminal["id"].as_str().unwrap(),
                terminal["generation"].as_u64().unwrap()
            )
            .unwrap()
            .stop
            .is_some(),
        "the accepted Stop was recorded for the original generation"
    );
    scene.target_quota(20, Some(now() + 60 * MINUTE));
    let source_questions = scene.vendor.asked_of(&scene.pair.first);
    let target_questions = scene.target_questions();
    let notices = scene.core.service().notifications.test_shown().len();

    look(&scene.core, due).await;
    look(&scene.core, due + HALF_HOUR).await;

    assert_eq!(scene.target_questions(), target_questions);
    scene.no_start();
    let result = owner
        .req("terminal.list", json!({"project_id":scene.pair.project}))
        .await;
    let tab = ok(&result)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == terminal["id"])
        .unwrap();
    assert_eq!(tab["generation"], terminal["generation"]);
    let source_questions_after = scene.vendor.asked_of(&scene.pair.first);
    let notices_after = scene.core.service().notifications.test_shown().len();
    let standing = stops_for_account(&scene.core, &scene.pair.first);
    let wait = tab["waits"]["reason"].as_str();
    assert_eq!(
        (standing, wait, source_questions_after, notices_after),
        (Vec::new(), None, source_questions, notices),
        "a person's Stop clears the undated wait, quota questions and any further wait notice"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_of_an_ended_undated_cut_clears_the_wait_with_recovery_off() {
    a_person_stops_the_undated_cut(true, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_of_an_ended_undated_cut_clears_the_wait_with_recovery_on() {
    a_person_stops_the_undated_cut(true, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_of_a_running_undated_cut_clears_the_wait() {
    a_person_stops_the_undated_cut(false, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lost_undated_cut_stays_down_when_reset_recovery_is_off() {
    let (mut scene, mut owner) = Retry::new(false).await;
    set_reset_recovery(&mut owner, &scene.stopped[0], true, false).await;
    scene.first_refusal(Some("reading_full")).await;
    scene.target_quota(20, Some(now() + 60 * MINUTE));
    drop(owner);
    scene.core.restart();
    let _owner = scene.core.owner().await;
    assert_source_ended(&scene);

    let service = scene.core.service();
    service.notifications.test_capture(&service);
    let due = scene.first_look + HALF_HOUR;
    let source_questions = scene.vendor.asked_of(&scene.pair.first);
    let target_questions = scene.target_questions();
    look(&scene.core, due).await;
    scene.no_start();
    assert_eq!(
        scene.target_questions(),
        target_questions,
        "reset recovery is off"
    );
    assert_eq!(
        scene.vendor.asked_of(&scene.pair.first),
        source_questions,
        "a lost cut with reset recovery off did not ask the source again"
    );
    assert!(service.notifications.test_shown().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turning_reset_recovery_back_on_keeps_the_saved_undated_cut_look() {
    let (mut scene, mut owner) = Retry::new(false).await;
    let role = scene.stopped[0]["role"]["id"].clone();
    let policy = {
        let service = scene.core.service();
        let shared = service.store_handle().unwrap();
        shared
            .lock()
            .unwrap()
            .recovery_policy(role.as_str().unwrap())
            .unwrap()
            .unwrap()
    };
    assert!(policy.on_reset);
    let args = |reset| {
        json!({"role_id":role, "on_reboot":false, "on_reset":reset,
            "on_crash":false, "authority":"ade", "expect_revision":policy.revision})
    };
    ok(&owner.req("role.recovery.set", args(true)).await);
    scene.first_refusal(Some("reading_full")).await;
    drop(owner);
    scene.core.restart();
    let mut owner = scene.core.owner().await;
    assert_source_ended(&scene);

    let id = scene.stopped[0]["terminal"]["id"].as_str().unwrap();
    let path = format!("$.undated_limit_wait.moves.\"{id}\".next_at");
    let saved_due = || {
        scene
            .core
            .db()
            .query_row(
                "SELECT json_extract(extra_charge_evidence, ?2) FROM accounts WHERE id = ?1",
                [&scene.pair.first.id, &path],
                |row| row.get::<_, Option<i64>>(0),
            )
            .unwrap()
    };
    let next = scene.first_look + HALF_HOUR;
    assert_eq!(saved_due(), Some(next));

    ok(&owner.req("role.recovery.set", args(false)).await);
    scene.target_quota(20, Some(now() + 60 * MINUTE));
    scene.no_question_before(next - 2).await;
    assert_eq!(saved_due(), Some(next), "off keeps the saved move slot");

    ok(&owner.req("role.recovery.set", args(true)).await);
    scene.no_question_before(next - 1).await;
    scene.start_at(next).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turning_off_reset_recovery_during_a_lost_cut_starts_neither_program() {
    let (mut scene, mut owner) = Retry::new(false).await;
    let worker = &scene.stopped[0];
    let terminal = &worker["terminal"];
    let id = terminal["id"].as_str().unwrap();
    set_reset_recovery(&mut owner, worker, false, true).await;
    scene.first_refusal(Some("reading_full")).await;
    scene.target_quota(20, Some(now() + 60 * MINUTE));
    drop(owner);
    scene.core.restart();
    let mut owner = scene.core.owner().await;
    assert_source_ended(&scene);

    let service = scene.core.service();
    let pack = service.pty.park_handover_pack_of(id);
    let wait_for_pack = pack.clone();
    let due = scene.first_look + HALF_HOUR;
    let attempt = tokio::task::spawn_blocking(move || {
        service.pty.test_look_at_undated_limits(&service, due);
    });
    let parked = tokio::task::spawn_blocking(move || wait_for_pack.parks_within(BOUND))
        .await
        .unwrap();
    let switch = if parked {
        Some(
            owner
                .req(
                    "role.recovery.set",
                    json!({"role_id":worker["role"]["id"], "on_reboot":false, "on_reset":false,
                        "on_crash":false, "authority":"ade",
                        "expect_revision":worker["role"]["recovery"]["revision"]}),
                )
                .await,
        )
    } else {
        None
    };
    pack.open();
    attempt.await.unwrap();
    ok(&switch.expect("the checked successor reached the handover before the switch changed"));

    scene.no_start();
    let result = owner
        .req("terminal.list", json!({"project_id":scene.pair.project}))
        .await;
    let tab = ok(&result)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == id)
        .unwrap();
    assert_eq!(tab["generation"], terminal["generation"]);
    assert_eq!(
        tab["waits"]["obstacle"], "off",
        "the tab says why the ended agent stays down"
    );
}
