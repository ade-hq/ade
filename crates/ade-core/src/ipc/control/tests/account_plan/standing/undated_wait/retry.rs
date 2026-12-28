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
        let answer = Arc::clone(&reply);
        let launches = fake_codex_with_limit_reply(
            &core,
            "0.177.0",
            move |_, method| {
                if matches!(method, "account/read" | "account/rateLimits/read") {
                    counted.fetch_add(1, Ordering::SeqCst);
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
        allow(&mut owner, &worker, "ade", &["reboot", "reset"], 0).await;
        let original_session = worker.launch.session;
        let mut stopped = vec![json!({"role":{"id":worker.id},"terminal":worker.terminal})];
        if two_workers {
            let worker = limited_worker(&core, &mut owner, &pair, "second").await;
            allow(&mut owner, &worker, "ade", &["reboot", "reset"], 0).await;
            stopped.push(json!({"role":{"id":worker.id},"terminal":worker.terminal}));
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
            fs::write(&provider, ANOTHER_PROVIDER).unwrap();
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_next_undated_cut_look_survives_a_core_restart() {
    let (mut scene, owner) = Retry::new(false).await;
    scene.first_refusal(Some("reading_full")).await;
    let shown = scene.core.service().notifications.test_shown().len();
    drop(owner);
    scene.core.restart();
    let _owner = scene.core.owner().await;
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
