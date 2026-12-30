//! The same window return through the real core with a stand-in Antigravity CLI.

use super::*;
use crate::{
    store::{Episode, EpisodeState},
    wire::accounts::{LimitSource, LimitVerdict},
};

struct Window {
    core: Core,
    owner: Client,
    project: String,
    account: Account,
    terminal: Value,
    session: String,
    waiting: Episode,
}

impl Window {
    async fn reopen() -> Self {
        let mut core = Core::start_fixture(
            FakeContainment::Cgroup,
            "recovery_tick_ms = 600000\nreading_min_interval_ms = 1\n",
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
        );
        core.service().pty.test_park_periodic_gate_checks();
        core.service().pty.test_queue_turn_gates();
        let mut owner = core.owner().await;
        let project = core.project("team");
        let (account, _, launches) = failed_answers::agy(&core, &mut owner).await;
        let started =
            unseen_payer::the_person_starts(&mut owner, &project, &launches, (&account, true))
                .await;
        let role = started["role"]["id"].as_str().unwrap();
        let terminal = started["terminal"].clone();
        let session = unseen_payer::has_a_session(&core, &account, &terminal).await;

        let payload = json!({"conversation_id":session, "agent_state":"idle"});
        let report = serde_json::from_value(json!({
            "terminal_id":terminal["id"], "generation":terminal["generation"],
            "source":"antigravity_hook", "event":"statusline",
            "payload_bytes":payload.to_string().len(), "payload":payload, "truncated":false
        }))
        .unwrap();
        {
            let service = core.service();
            assert!(matches!(
                service.pty.adapter_report(&service, &report, None),
                crate::agents::ReportOutcome::Accepted
            ));
        }
        wait("Antigravity waiting for the person before close", || {
            (adapter(&core, &terminal)?["binding"]["state"] == "waiting_input").then_some(())
        })
        .await;
        let reset = now() + FIVE_HOURS;
        reading(&core, &account, LimitVerdict::Full, reset, now());
        let closed = close(&mut owner).await;
        let closed = ok(&closed);
        assert_eq!(closed["failures"], json!([]), "{closed}");
        assert_eq!(closed["stopped"].as_array().unwrap().len(), 1, "{closed}");
        assert_eq!(closed["stopped"][0]["role_id"], role, "{closed}");

        core.restart_with(|service| service.pty.test_park_periodic_gate_checks());
        let mut owner = core.owner().await;
        let lines = summary(&mut owner).await;
        assert_eq!(lines[0]["state"], "waiting_limit", "{lines}");
        assert_eq!(lines[0]["resets_at"], timestamp(reset), "{lines}");
        let service = core.service();
        let shared = service.store_handle().unwrap();
        let waiting = shared
            .lock()
            .unwrap()
            .open_episode(role)
            .unwrap()
            .expect("Antigravity's refused window restore must open a wait");
        assert!(waiting.is_window_restore());
        assert_eq!(waiting.state, EpisodeState::Waiting);
        assert_eq!(waiting.wait_due_at, Some(reset));
        assert_eq!(
            waiting.session,
            Some((AccountClient::Antigravity, session.clone()))
        );
        assert!(
            launches.try_recv().is_err(),
            "Antigravity started on full quota"
        );

        Self {
            core,
            owner,
            project,
            account,
            terminal,
            session,
            waiting,
        }
    }

    fn room(&self) {
        let service = self.core.service();
        let shared = service.store_handle().unwrap();
        let account_changed = shared
            .lock()
            .unwrap()
            .account(&self.account.id)
            .unwrap()
            .unwrap()
            .changed_at();
        let after = account_changed.max(self.waiting.checked_at.unwrap());
        wait_blocking("a newer reading", || now() > after);
        reading(
            &self.core,
            &self.account,
            LimitVerdict::Room,
            now() + FIVE_HOURS,
            now(),
        );
    }

    fn pass(&self) -> tokio::task::JoinHandle<()> {
        let service = self.core.service();
        let before = service.recovery.passes_begun();
        tokio::task::spawn_blocking(move || {
            crate::supervisor::duty::tick(&service);
            assert_eq!(service.recovery.passes_begun(), before + 1);
        })
    }

    fn episode(&self) -> Episode {
        self.core
            .service()
            .store_handle()
            .unwrap()
            .lock()
            .unwrap()
            .episode_of(&self.waiting.role_id, self.waiting.generation)
            .unwrap()
            .unwrap()
    }

    fn assert_down(&self, vendor: &Vendor) {
        assert!(vendor.launches.try_recv().is_err(), "Antigravity launched");
        assert!(
            adapter(
                &self.core,
                &json!({"id":self.terminal["id"], "generation":2})
            )
            .is_none(),
            "Antigravity prepared a successor"
        );
    }
}

/// Separate the reading that qualifies the retry from the answer to its billing question.
fn reading(core: &Core, account: &Account, verdict: LimitVerdict, reset: i64, at: i64) {
    let service = core.service();
    let shared = service.store_handle().unwrap();
    let mut db = shared.lock().unwrap();
    let mut row = db.account(&account.id).unwrap().unwrap();
    let mut reading = row
        .account
        .limits
        .clone()
        .expect("the initial Antigravity reading");
    assert_eq!(reading.source, LimitSource::AgyUsage);
    reading.verdict = verdict;
    reading.read_at = timestamp(at);
    let full = verdict == LimitVerdict::Full;
    let used = if full { 100 } else { 60 };
    for window in &mut reading.windows {
        window.used_percent = Some(used.into());
        window.reached = full;
        window.resets_at = Some(timestamp(reset));
    }
    assert!(
        db.save_limit_answer(&mut row, reading, None, at, at)
            .unwrap()
    );
    assert_eq!(service.start_limit_at_restore(&row, at).0, verdict);
}

#[derive(Clone, Copy)]
enum Reply {
    Room,
    Silent,
    OldVersion,
}

struct Vendor {
    versions: Arc<AtomicUsize>,
    asked: mpsc::Receiver<()>,
    release: Arc<AtomicBool>,
    usage_open: Arc<AtomicBool>,
    launches: mpsc::Receiver<Launch>,
}

impl Vendor {
    fn install(core: &Core, reply: Reply, hold: bool) -> Self {
        let (asked, questions) = mpsc::channel();
        let (started, launches) = mpsc::channel();
        let release = Arc::new(AtomicBool::new(!hold));
        let release_client = release.clone();
        let usage_open = Arc::new(AtomicBool::new(false));
        let pending = usage_open.clone();
        let versions = Arc::new(AtomicUsize::new(0));
        let version_reads = versions.clone();
        let program = core.root.path().canonicalize().unwrap().join("bin/agy");
        core.machine.register_program(
            program,
            Arc::new(move |ctx: ProcCtx, args| {
                if args == ["--version"] {
                    version_reads.fetch_add(1, Ordering::AcqRel);
                    let version = match reply {
                        Reply::OldVersion => b"1.5.31\n",
                        _ => b"1.5.32\n",
                    };
                    ctx.write_out(version).unwrap();
                    return;
                }
                if args == ["usage", "--json"] {
                    pending.store(true, Ordering::Release);
                    let _ = asked.send(());
                    while !release_client.load(Ordering::Acquire) {
                        if !matches!(ctx.sleep(Duration::from_millis(10)), Ok(None)) {
                            pending.store(false, Ordering::Release);
                            return;
                        }
                    }
                    pending.store(false, Ordering::Release);
                    match reply {
                        Reply::Silent => ctx.exit(1),
                        _ => ctx.write_out(&failed_answers::agy_usage()).unwrap(),
                    }
                    return;
                }
                if args == ["--output-format", "json", "models"] {
                    ctx.exit(1);
                    return;
                }
                let input_bytes = Arc::new(AtomicUsize::new(0));
                started
                    .send(Launch {
                        pid: ctx.pid(),
                        env: ctx.environment().clone(),
                        session: args
                            .windows(2)
                            .find(|pair| pair[0] == "--conversation")
                            .map(|pair| pair[1].clone())
                            .unwrap_or_default(),
                        args,
                        input_bytes: input_bytes.clone(),
                    })
                    .unwrap();
                loop {
                    match ctx.next_event(true, BOUND) {
                        Ok(Event::Input(bytes)) => {
                            input_bytes.fetch_add(bytes.len(), Ordering::AcqRel);
                        }
                        Ok(Event::Tick | Event::Resize(_)) => {}
                        Ok(Event::Eof | Event::Signal(_)) | Err(_) => break,
                    }
                }
            }),
        );
        Self {
            versions,
            asked: questions,
            release,
            usage_open,
            launches,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn antigravity_window_retry_resumes_the_original_session_once_without_a_turn() {
    let window = Window::reopen().await;
    let vendor = Vendor::install(&window.core, Reply::Room, false);
    window.room();
    window.pass().await.unwrap();

    let back = terminal_generation(&window.core, &window.terminal, 2)
        .expect("proved Antigravity room did not bring the original terminal back");
    let launch = vendor.launches.recv_timeout(BOUND).unwrap();
    assert_eq!(launch.session, window.session);
    assert!(launch.args.iter().all(|arg| !arg.starts_with("--prompt")));
    let view = adapter(&window.core, &back).unwrap();
    assert_eq!(view["binding"]["session"]["id"], window.session);
    assert_eq!(view["binding"]["session_mode"], "resume");
    assert_eq!(window.episode().attempts, 1);
    assert_eq!(vendor.asked.try_iter().count(), 1, "one payer question");
    assert_eq!(
        vendor.versions.load(Ordering::Acquire),
        1,
        "one version check"
    );

    window.pass().await.unwrap();
    assert_eq!(launch.input_bytes.load(Ordering::Acquire), 0);
    assert!(
        vendor.launches.try_recv().is_err(),
        "Antigravity launched twice"
    );
    assert!(
        vendor.asked.try_recv().is_err(),
        "Antigravity was asked after launch"
    );
    assert!(
        adapter(&window.core, &json!({"id":back["id"], "generation":3})).is_none(),
        "Antigravity prepared a second successor"
    );
}

async fn permanently_refused(reply: Reply, credits_on: bool) {
    let window = Window::reopen().await;
    let service = window.core.service();
    service.notifications.test_capture(&service);
    let vendor = Vendor::install(&window.core, reply, false);
    if credits_on {
        fs::write(
            window.account.home.join("settings.json"),
            r#"{"useG1Credits":true}"#,
        )
        .unwrap();
    }
    window.room();
    window.pass().await.unwrap();
    window.assert_down(&vendor);
    let ended = window.episode();
    assert_eq!(
        ended.state,
        EpisodeState::Failed,
        "permanent refusal left Antigravity waiting"
    );
    assert_eq!(ended.id, window.waiting.id);
    assert_eq!(ended.attempts, 0);
    assert_eq!(ended.reason.as_deref(), Some("billing_route"));
    assert!(ended.due_at.is_none());
    let notices = service.notifications.test_shown();
    assert_eq!(notices.len(), 1, "one billing refusal notice");
    let expected_versions = usize::from(!credits_on);
    assert_eq!(vendor.versions.load(Ordering::Acquire), expected_versions);
    assert_eq!(vendor.asked.try_iter().count(), usize::from(!credits_on));

    window.room();
    window.pass().await.unwrap();
    window.assert_down(&vendor);
    assert_eq!(window.episode(), ended);
    assert_eq!(service.notifications.test_shown(), notices);
    assert_eq!(vendor.versions.load(Ordering::Acquire), expected_versions);
    assert!(vendor.asked.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn antigravity_window_retry_closes_once_when_credits_are_enabled() {
    permanently_refused(Reply::Room, true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn antigravity_window_retry_closes_once_for_an_unsupported_version() {
    permanently_refused(Reply::OldVersion, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn antigravity_window_retry_keeps_the_wait_when_the_client_does_not_answer() {
    let window = Window::reopen().await;
    let service = window.core.service();
    service.notifications.test_capture(&service);
    let vendor = Vendor::install(&window.core, Reply::Silent, false);
    window.room();
    window.pass().await.unwrap();

    assert_eq!(
        vendor.asked.try_iter().count(),
        1,
        "the retry never asked Antigravity for billing proof"
    );
    window.assert_down(&vendor);
    let waiting = window.episode();
    assert_eq!(waiting.id, window.waiting.id);
    assert_eq!(waiting.state, EpisodeState::Waiting);
    assert_eq!(waiting.attempts, 0);
    assert_eq!(waiting.due_at, window.waiting.due_at);
    assert_eq!(waiting.wait_due_at, window.waiting.wait_due_at);
    assert_eq!(waiting.deadline_at, window.waiting.deadline_at);
    assert!(waiting.checked_at > window.waiting.checked_at);
    assert!(service.notifications.test_shown().is_empty());

    window.pass().await.unwrap();
    window.assert_down(&vendor);
    assert!(
        vendor.asked.try_recv().is_err(),
        "asked again without newer room"
    );
    assert_eq!(vendor.versions.load(Ordering::Acquire), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn antigravity_window_retry_allows_another_project_agent_to_start_during_its_question() {
    let mut window = Window::reopen().await;
    let other = Account::register(
        &window.core,
        &mut window.owner,
        "other",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    other.reading(&window.core, 20, now() + FIVE_HOURS);
    let vendor = Vendor::install(&window.core, Reply::Room, true);
    window.room();
    let pass = window.pass();

    let heard = vendor.asked.recv_timeout(BOUND);
    let started = if heard.is_ok() {
        let args = json!({
            "project_id":window.project,
            "role":{"key":"other", "title":"Other"},
            "client":"claude_code", "account_id":other.id,
            "cwd":{"kind":"project"}, "control":{"set":"worker"}
        });
        Some(
            tokio::time::timeout(
                BOUND,
                window.owner.mutation("agent.start", args, Uuid::now_v7()),
            )
            .await,
        )
    } else {
        None
    };
    let still_held = vendor.usage_open.load(Ordering::Acquire) && !pass.is_finished();
    vendor.release.store(true, Ordering::Release);
    pass.await.unwrap();

    heard.expect("the window retry never asked Antigravity for billing proof");
    let started = started
        .unwrap()
        .expect("another agent in the project could not start during the question");
    assert_account(ok(&started), &other);
    assert!(
        still_held,
        "Start must answer while the usage question is still open"
    );
    assert!(terminal_generation(&window.core, &ok(&started)["terminal"], 1).is_some());
    let launch = vendor.launches.recv_timeout(BOUND).unwrap();
    assert_eq!(launch.session, window.session);
    assert!(vendor.asked.try_recv().is_err());
    assert_eq!(vendor.versions.load(Ordering::Acquire), 1);
}
