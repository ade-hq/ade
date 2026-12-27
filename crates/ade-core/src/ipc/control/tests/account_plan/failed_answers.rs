//! A manual check between a fresh reading and the next gate or start.
use super::*;

mod launch_roads;

async fn check(owner: &mut Client, account: &Account) {
    let response = owner
        .req("account.check_sign_in", json!({"account_id":account.id}))
        .await;
    assert_eq!(ok(&response)["account"]["id"], account.id);
}

fn still_running(core: &Core, account: &Account, terminal: &Value, pid: u32) {
    let service = core.service();
    service
        .pty
        .test_enforce_gate_scope(&service, GateScope::Account(account.id.clone()));
    assert!(terminal_generation(core, terminal, 1).is_some());
    assert!(core.machine.identity_of(pid).is_some());
    assert!(move_states(core, terminal).is_empty());
    assert!(adapter(core, terminal).unwrap()["binding"]["gate_stop"].is_null());
}

async fn codex_pair(core: &Core, owner: &mut Client, project: &str) -> Account {
    let first = Account::create_codex(owner, "codex-first").await;
    let second = Account::create_codex(owner, "codex-second").await;
    for account in [&first, &second] {
        account.catalogue(&["gpt-6.2-sol"]);
        account.reading(core, 20, now() + 3_600_000);
    }
    plan(core, project, &[(&first, None), (&second, None)], &[], true);
    first
}

fn codex(core: &Core) -> (mpsc::Receiver<Launch>, Arc<AtomicBool>) {
    let fail = Arc::new(AtomicBool::new(false));
    let next = fail.clone();
    let launches = fake_codex_with_probe(core, move |ctx| {
        if next.swap(false, Ordering::AcqRel) {
            ctx.exit(1);
        }
    });
    (launches, fail)
}

async fn fail_codex_check(owner: &mut Client, account: &Account, fail: &AtomicBool) {
    fail.store(true, Ordering::Release);
    check(owner, account).await;
    assert!(!fail.load(Ordering::Acquire));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_codex_check_does_not_stop_or_move_a_running_agent() {
    let core = Core::start(FakeContainment::Cgroup);
    let (launches, fail) = codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let first = codex_pair(&core, &mut owner, &project).await;
    let started = start_codex(&mut owner, &project, &first, "worker").await;
    let launch = launches.recv_timeout(BOUND).unwrap();
    let terminal = &started["terminal"];
    prove_codex(&core, terminal, &launch, false).await;
    fail_codex_check(&mut owner, &first, &fail).await;
    still_running(&core, &first, terminal, launch.pid);
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_codex_check_does_not_pass_over_the_first_account_at_start() {
    let core = Core::start(FakeContainment::Cgroup);
    let (launches, fail) = codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let first = codex_pair(&core, &mut owner, &project).await;
    fail_codex_check(&mut owner, &first, &fail).await;
    let response = start(&mut owner, &project, "after-check").await;
    assert_account(ok(&response), &first);
    let launch = launches.recv_timeout(BOUND).unwrap();
    assert_eq!(
        launch.env.get(OsStr::new("CODEX_HOME")),
        Some(first.home.as_os_str())
    );
}

pub(super) fn agy_usage() -> Vec<u8> {
    let mut usage: Value = serde_json::from_slice(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/antigravity/usage/recorded.json"
    )))
    .unwrap();
    for group in usage["command"]["data"]["groups"].as_array_mut().unwrap() {
        for bucket in group["buckets"].as_array_mut().unwrap() {
            bucket["remaining_fraction"] = json!(0.4);
            bucket["reset_time"] = json!(timestamp(now() + 3_600_000));
        }
    }
    usage.to_string().into_bytes()
}

/// Antigravity has one home. Its next start needs room in that home's windows.
pub(super) async fn agy(
    core: &Core,
    owner: &mut Client,
) -> (Account, Arc<AtomicUsize>, mpsc::Receiver<u32>) {
    agy_with_kind(
        core,
        owner,
        crate::wire::accounts::AccountKind::Subscription,
    )
    .await
}

pub(super) async fn agy_with_kind(
    core: &Core,
    owner: &mut Client,
    kind: crate::wire::accounts::AccountKind,
) -> (Account, Arc<AtomicUsize>, mpsc::Receiver<u32>) {
    agy_stand_in(core, owner, kind, false).await
}

pub(super) async fn agy_with_catalogue(
    core: &Core,
    owner: &mut Client,
) -> (Account, Arc<AtomicUsize>, mpsc::Receiver<u32>) {
    agy_stand_in(
        core,
        owner,
        crate::wire::accounts::AccountKind::Subscription,
        true,
    )
    .await
}

fn agy_models() -> Value {
    json!({"status":"SUCCESS", "num_turns":0,
    "usage":{"total_tokens":0}, "command":{"name":"models","data":{"models":[
        {"id":"gemini-4-neon-high","label":"Gemini 4 Neon High"}
    ]}}})
}

async fn agy_stand_in(
    core: &Core,
    owner: &mut Client,
    kind: crate::wire::accounts::AccountKind,
    replies_with_models: bool,
) -> (Account, Arc<AtomicUsize>, mpsc::Receiver<u32>) {
    let program = core.root.path().join("bin/agy");
    fs::write(&program, "").unwrap();
    let failed = Arc::new(AtomicUsize::new(0));
    let count = failed.clone();
    let (send, receive) = mpsc::channel();
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"1.5.32\n").unwrap();
            } else if args == ["usage", "--json"] {
                if count.load(Ordering::Acquire) == 0 {
                    ctx.write_out(&agy_usage()).unwrap();
                } else {
                    count.fetch_add(1, Ordering::AcqRel);
                    ctx.exit(1);
                }
            } else if args == ["--output-format", "json", "models"] {
                if replies_with_models {
                    ctx.write_out(agy_models().to_string().as_bytes()).unwrap();
                } else {
                    ctx.exit(1);
                }
            } else {
                send.send(ctx.pid()).unwrap();
                while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                    ctx.next_event(true, BOUND)
                {}
            }
        }),
    );
    let home = core
        .service()
        .platform
        .paths
        .home()
        .join(".gemini/antigravity-cli");
    fs::create_dir_all(&home).unwrap();
    let registration = owner.mutation("account.register", json!({
        "client":"antigravity", "kind":kind, "path":home, "label":"agy-one", "overage":"none"
    }), Uuid::now_v7()).await;
    let account = Account::from_response(&registration, AccountClient::Antigravity);
    (account, failed, receive)
}

/// A named model in the plan starts through the agent's ordinary control entry point.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_proved_antigravity_subscription_starts_from_the_plan() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (account, _, _) = agy(&core, &mut owner).await;
    let seat = all_accounts::unchecked(&core, &mut owner, "seat").await;
    all_accounts::can_charge(&mut owner, &seat).await;
    let (_, process) = core
        .launch(&mut owner, &project, &seat.id, "pm", "pm")
        .await;
    let (mut pm, _) = core.capability(&process).await;
    plan(&core, &project, &[(&account, None)], &[], true);

    fs::write(
        account.home.join("settings.json"),
        r#"{"useG1Credits":false}"#,
    )
    .unwrap();
    let (send, launches) = mpsc::channel();
    let quota_reads = Arc::new(AtomicUsize::new(0));
    let usage_calls = quota_reads.clone();
    core.machine.register_program(
        core.root.path().join("bin/agy"),
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"1.5.32\n").unwrap();
            } else if args == ["usage", "--json"] {
                usage_calls.fetch_add(1, Ordering::AcqRel);
                ctx.write_out(&agy_usage()).unwrap();
            } else if args == ["--output-format", "json", "models"] {
                ctx.write_out(agy_models().to_string().as_bytes()).unwrap();
            } else {
                let settings = args
                    .windows(2)
                    .find(|pair| pair[0] == "--settings")
                    .unwrap();
                let settings: Value =
                    serde_json::from_slice(&fs::read(&settings[1]).unwrap()).unwrap();
                send.send(settings).unwrap();
                while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                    ctx.next_event(true, BOUND)
                {}
            }
        }),
    );
    let features = [FEATURES, &["account_model_catalog"]].concat();
    let (mut catalog_window, _) = core.hello(core.owner_pid, None, &features).await;
    let catalog = catalog_window
        .req(
            "account.model_options_refresh",
            json!({
                "client":"antigravity", "account_id":account.id, "mode":"force"
            }),
        )
        .await;
    assert_eq!(
        ok(&catalog)["models"][0]["id"],
        "gemini-4-neon-high",
        "{catalog}"
    );

    let before = quota_reads.load(Ordering::Acquire);
    let started = pm
        .mutation(
            "agent.start",
            json!({
                "project_id":project, "role":{"key":"worker", "title":"worker"},
                "client":"antigravity", "model":"gemini-4-neon-high",
                "cwd":{"kind":"project"}, "control":{"set":"worker"}, "prompt":"Count the rows"
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(
        started["ok"], true,
        "the proved subscription should start: {started}"
    );
    assert_account(ok(&started), &account);
    let settings = launches.recv_timeout(BOUND).unwrap();
    assert_eq!(settings["useG1Credits"], false);
    assert_eq!(settings["modelProvider"], "");
    assert_eq!(quota_reads.load(Ordering::Acquire), before + 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_named_antigravity_start_stores_the_quota_reply_before_applying_the_gates() {
    for used in [10, 100] {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let (account, _, _) = agy(&core, &mut owner).await;
        let seat = all_accounts::unchecked(&core, &mut owner, "seat").await;
        all_accounts::can_charge(&mut owner, &seat).await;
        let (_, process) = core
            .launch(&mut owner, &project, &seat.id, "pm", "pm")
            .await;
        let (mut pm, _) = core.capability(&process).await;
        plan(&core, &project, &[(&account, None)], &[], false);
        account.reading_at(&core, 20, now() + FIVE_HOURS, now() - 6 * 60_000);

        let mut usage: Value = serde_json::from_slice(&agy_usage()).unwrap();
        for group in usage["command"]["data"]["groups"].as_array_mut().unwrap() {
            for bucket in group["buckets"].as_array_mut().unwrap() {
                bucket["remaining_fraction"] = json!(f64::from(100 - used) / 100.0);
            }
        }
        let (sent, launches) = mpsc::channel();
        core.machine.register_program(
            core.root.path().join("bin/agy"),
            Arc::new(move |ctx: ProcCtx, args| {
                if args == ["--version"] {
                    ctx.write_out(b"1.5.32\n").unwrap();
                } else if args == ["usage", "--json"] {
                    ctx.write_out(usage.to_string().as_bytes()).unwrap();
                } else if args == ["--output-format", "json", "models"] {
                    ctx.exit(1);
                } else {
                    sent.send(ctx.pid()).unwrap();
                    while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                        ctx.next_event(true, BOUND)
                    {}
                }
            }),
        );

        let started = pm
            .mutation(
                "agent.start",
                json!({
                    "project_id":project,"role":{"key":"worker","title":"worker"},
                    "client":"antigravity","account_id":account.id,
                    "cwd":{"kind":"project"},"control":{"set":"worker"},"prompt":"Count the rows"
                }),
                Uuid::now_v7(),
            )
            .await;
        if used == 10 {
            assert_account(ok(&started), &account);
            launches.recv_timeout(BOUND).unwrap();
        } else {
            assert_eq!(
                started["error"]["details"]["reason"], "vendor_limit_reached",
                "{started}"
            );
            assert!(launches.try_recv().is_err());
        }
        let row = core
            .service()
            .store_handle()
            .unwrap()
            .lock()
            .unwrap()
            .account(&account.id)
            .unwrap()
            .unwrap();
        let reading = row
            .account
            .limits
            .expect("the launch did not keep the quota reply");
        assert!(!reading.windows.is_empty());
        assert!(
            reading.windows.iter().all(|window| {
                window
                    .used_percent
                    .as_ref()
                    .and_then(serde_json::Number::as_f64)
                    == Some(f64::from(used))
            }),
            "{reading:?}"
        );
        let cards = owner
            .req("control.approval.list", json!({"project_id":project}))
            .await;
        assert_eq!(ok(&cards)["approvals"], json!([]), "{cards}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cold_antigravity_plan_reads_models_before_choosing_how_to_start() {
    for (by_agent, credits_on) in [(false, false), (true, false), (true, true)] {
        let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let (account, _, _) = agy(&core, &mut owner).await;
        let seat = all_accounts::unchecked(&core, &mut owner, "seat").await;
        all_accounts::can_charge(&mut owner, &seat).await;
        all_accounts::works_on_all(&core, &project);
        fs::write(
            account.home.join("settings.json"),
            json!({"useG1Credits": credits_on}).to_string(),
        )
        .unwrap();
        let (send, launches) = mpsc::channel();
        let model_reads = Arc::new(AtomicUsize::new(0));
        let reads = model_reads.clone();
        core.machine.register_program(
            core.root.path().join("bin/agy"),
            Arc::new(move |ctx: ProcCtx, args| {
                if args == ["--version"] {
                    ctx.write_out(b"1.5.32\n").unwrap();
                } else if args == ["usage", "--json"] {
                    ctx.write_out(&agy_usage()).unwrap();
                } else if args == ["--output-format", "json", "models"] {
                    reads.fetch_add(1, Ordering::AcqRel);
                    let list = json!({"status":"SUCCESS", "num_turns":0,
                    "usage":{"total_tokens":0}, "command":{"name":"models","data":{"models":[
                        {"id":"gemini-4-neon-high","label":"Gemini 4 Neon High"}
                    ]}}});
                    ctx.write_out(list.to_string().as_bytes()).unwrap();
                } else {
                    let settings = args
                        .windows(2)
                        .find(|pair| pair[0] == "--settings")
                        .map(|pair| fs::read(&pair[1]).unwrap());
                    let settings: Value = settings
                        .as_deref()
                        .map(|bytes| serde_json::from_slice(bytes).unwrap())
                        .unwrap_or(Value::Null);
                    send.send(settings).unwrap();
                    while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                        ctx.next_event(true, BOUND)
                    {}
                }
            }),
        );

        core.restart();
        let mut owner = core.owner().await;
        let mut asker = if by_agent {
            let (_, process) = core
                .launch(&mut owner, &project, &seat.id, "pm", "pm")
                .await;
            core.capability(&process).await.0
        } else {
            owner
        };
        assert_eq!(model_reads.load(Ordering::Acquire), 0);
        let started = asker
            .mutation(
                "agent.start",
                json!({
                    "project_id":project, "role":{"key":"worker", "title":"Worker"},
                    "client":"antigravity", "model":"gemini-4-neon-high", "cwd":{"kind":"project"},
                    "control":{"set":"worker"}, "prompt":"Count the rows"
                }),
                Uuid::now_v7(),
            )
            .await;
        assert_eq!(
            model_reads.load(Ordering::Acquire),
            1,
            "cold start: {started}"
        );
        if credits_on {
            assert_eq!(started["ok"], false, "{started}");
            assert!(launches.try_recv().is_err());
        } else {
            assert_account(ok(&started), &account);
            let settings = launches.recv_timeout(BOUND).unwrap();
            assert_eq!(settings["useG1Credits"], false, "{settings}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_tries_claude_after_antigravity_gives_no_proof() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (antigravity, _, _) = agy(&core, &mut owner).await;
    let claude = Account::register(
        &core,
        &mut owner,
        "second",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    claude.reading(&core, 20, now() + 3_600_000);
    plan(
        &core,
        &project,
        &[(&antigravity, None), (&claude, None)],
        &[],
        false,
    );
    keep_model::policy(&core, |policy| {
        policy["kinds"]["implementation"] = json!([
            {"client":"antigravity", "model":"gemini-4-neon-high", "tier":3, "effort":null},
            {"client":"claude_code", "model":"claude-sonnet-5-5", "tier":3, "effort":"high"}
        ]);
    });
    let reads = Arc::new(AtomicUsize::new(0));
    let usage_calls = reads.clone();
    core.machine.register_program(
        core.root.path().join("bin/agy"),
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"1.5.32\n").unwrap();
            } else if args == ["usage", "--json"] {
                usage_calls.fetch_add(1, Ordering::AcqRel);
                ctx.exit(1);
            } else if args == ["--output-format", "json", "models"] {
                let answer = json!({"status":"SUCCESS","num_turns":0,"usage":{"total_tokens":0},
                "command":{"name":"models","data":{"models":[
                    {"id":"gemini-4-neon-high","label":"Gemini 4 Neon High"}
                ]}}});
                ctx.write_out(answer.to_string().as_bytes()).unwrap();
            } else {
                panic!("Antigravity started without a quota reply: {args:?}");
            }
        }),
    );
    let started = owner
        .mutation(
            "agent.start",
            json!({
                "project_id":project, "role":{"key":"worker","title":"Worker"},
                "by_plan":true, "cwd":{"kind":"project"}, "control":{"set":"worker"}
            }),
            Uuid::now_v7(),
        )
        .await;

    assert_eq!(
        started["ok"], true,
        "the silent account preempted Claude: {started}"
    );
    assert_account(ok(&started), &claude);
    assert_eq!(
        reads.load(Ordering::Acquire),
        1,
        "the plan tried Antigravity first"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_antigravity_move_checks_the_cold_program_and_waits_if_it_is_silent() {
    use crate::accounts::moves::{BillingCheck, RouteFailure};

    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let (account, _, launches) = agy(&core, &mut owner).await;
    let version_reads = Arc::new(AtomicUsize::new(0));
    let calls = version_reads.clone();
    let program = core.root.path().join("bin/agy");
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args| {
            assert_eq!(args, ["--version"]);
            if calls.fetch_add(1, Ordering::AcqRel) == 0 {
                ctx.exit(1);
            } else {
                ctx.write_out(b"1.5.32\n").unwrap();
            }
        }),
    );

    core.restart();
    let _ready = core.owner().await;
    let service = core.service();
    let row = service
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .account(&account.id)
        .unwrap()
        .unwrap();
    let env = service.platform.shells.base_environment(false).unwrap().env;
    let billing = BillingCheck {
        env: &env,
        codex_openai_thread: false,
    };
    let cwd = core.root.path();
    assert!(!service.move_billing_verified(&row, cwd, billing));
    assert!(
        matches!(
            service.recovery_route(&row, cwd, billing),
            Err(RouteFailure::Wait("antigravity_subscription_unverified"))
        ),
        "silence of the cold program should leave the move waiting"
    );
    assert!(service.recovery_route(&row, cwd, billing).is_ok());
    assert_eq!(version_reads.load(Ordering::Acquire), 2);
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_move_to_antigravity_with_credits_on_reports_a_metered_target() {
    use crate::{
        accounts::moves::{BillingCheck, RouteFailure},
        supervisor::recovery_reason::RecoveryEndReason,
    };

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let (account, _, launches) = agy(&core, &mut owner).await;
    let service = core.service();
    let row = service
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .account(&account.id)
        .unwrap()
        .unwrap();
    fs::write(
        account.home.join("settings.json"),
        r#"{"useG1Credits":true}"#,
    )
    .unwrap();
    let env = service.platform.shells.base_environment(false).unwrap().env;
    let billing = BillingCheck {
        env: &env,
        codex_openai_thread: false,
    };
    assert!(
        matches!(
            service.recovery_route(&row, core.root.path(), billing),
            Err(RouteFailure::GiveUp(RecoveryEndReason::Metered))
        ),
        "credits turned on after the stored answer are evidence of extra charges"
    );
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn antigravity_recovery_leaves_the_project_free_while_asking_for_quota() {
    use super::unseen_payer::{has_a_session, the_person_starts};

    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (account, _, launches) = agy(&core, &mut owner).await;
    let started = the_person_starts(&mut owner, &project, &launches, (&account, true)).await;
    has_a_session(&core, &account, &started["terminal"]).await;
    reboot_policy(&mut owner, &started).await;

    let (question, asked) = mpsc::channel();
    let (launched, spawn) = mpsc::channel();
    let release = Arc::new(AtomicBool::new(false));
    let release_client = release.clone();
    let quota_reads = Arc::new(AtomicUsize::new(0));
    let reads = quota_reads.clone();
    core.machine.register_program(
        core.root.path().join("bin/agy"),
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"1.5.32\n").unwrap();
            } else if args == ["usage", "--json"] {
                reads.fetch_add(1, Ordering::AcqRel);
                let _ = question.send(());
                while !release_client.load(Ordering::Acquire) {
                    if !matches!(ctx.sleep(Duration::from_millis(10)), Ok(None)) {
                        return;
                    }
                }
                ctx.write_out(&agy_usage()).unwrap();
            } else {
                launched.send(ctx.pid()).unwrap();
                while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                    ctx.next_event(true, BOUND)
                {}
            }
        }),
    );
    core.restart();

    let held = asked.recv_timeout(BOUND);
    let operations = core.service().pty.project_role_operations(&project);
    let deadline = Instant::now() + Duration::from_secs(2);
    let free = loop {
        if operations.try_lock().is_ok() {
            break true;
        }
        if Instant::now() >= deadline {
            break false;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    release.store(true, Ordering::Release);
    held.expect("recovery asked Antigravity for fresh quota");
    assert!(free, "the project was locked while Antigravity answered");
    spawn
        .recv_timeout(BOUND)
        .expect("the proved recovery started");
    assert_eq!(quota_reads.load(Ordering::Acquire), 1);
}

#[derive(Clone, Copy)]
enum AgyRefused {
    Key,
    OldVersion,
    UnknownVersion,
    Credits,
    Settings,
    GoogleCloud,
    NoReply,
}

async fn refuses_antigravity(change: AgyRefused, expected: &str) {
    use crate::{
        accounts::billing_route::pin_antigravity_subscription,
        agents::{
            antigravity,
            claude::{LaunchAccount, LaunchRequest},
        },
        wire::accounts::{AccountKind, ResolvedBy},
    };
    use ade_platform::Environment;

    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let (account, _, launches) = agy(&core, &mut owner).await;
    let service = core.service();
    let store = service.store_handle().unwrap();
    let mut row = store.lock().unwrap().account(&account.id).unwrap().unwrap();
    assert!(
        row.account.limits.is_some(),
        "the initial reading must have room"
    );
    let home = service.platform.paths.home();
    let inspected = core.root.path().join("bin/agy");
    let env = Environment::new();
    let configured = LaunchAccount {
        account_id: account.id.clone(),
        resolved_by: ResolvedBy::Project,
        kind: AccountKind::Subscription,
        program: inspected.clone(),
        home: None,
        client_version: Some("1.5.32".into()),
    };
    let terminal = Uuid::now_v7().to_string();
    let role = Uuid::now_v7().to_string();
    let mut launch = antigravity::launch(
        LaunchRequest {
            terminal_id: &terminal,
            role_id: &role,
            generation: 1,
            cwd: home,
            owner_home: home,
            account: &configured,
            resume: None,
            model: Some("gemini-4-neon-high"),
            effort: None,
            prompt: None,
            title: "Worker",
            forwarder: &inspected,
            generation_dir: core.root.path(),
        },
        env,
        now(),
    )
    .unwrap();

    match change {
        AgyRefused::Key => row.account.kind = AccountKind::ApiKey,
        AgyRefused::Credits => {
            fs::write(
                account.home.join("settings.json"),
                r#"{"useG1Credits":true}"#,
            )
            .unwrap();
        }
        AgyRefused::Settings => {
            fs::write(account.home.join("settings.json"), b"{").unwrap();
        }
        AgyRefused::GoogleCloud => {
            let config = home.join(".gemini/config");
            fs::create_dir_all(&config).unwrap();
            fs::write(
                config.join("config.json"),
                r#"{"userSettings":{"enableAdc":true}}"#,
            )
            .unwrap();
        }
        AgyRefused::OldVersion | AgyRefused::UnknownVersion | AgyRefused::NoReply => {
            core.machine.register_program(
                inspected,
                Arc::new(move |ctx: ProcCtx, args| {
                    if args == ["--version"] {
                        match change {
                            AgyRefused::OldVersion => ctx.write_out(b"1.5.31\n").unwrap(),
                            AgyRefused::UnknownVersion => ctx.write_out(b"no version\n").unwrap(),
                            _ => ctx.write_out(b"1.5.32\n").unwrap(),
                        }
                    } else if args == ["usage", "--json"] && !matches!(change, AgyRefused::NoReply)
                    {
                        ctx.write_out(&agy_usage()).unwrap();
                    } else {
                        ctx.exit(1);
                    }
                }),
            );
        }
    }
    let refused = pin_antigravity_subscription(&service, &row, &mut launch, None);
    assert_eq!(refused.err().map(|cause| cause.reason()), Some(expected));
    assert!(launch.antigravity_pin.is_none());
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_antigravity_key_cannot_pay_as_a_subscription() {
    refuses_antigravity(AgyRefused::Key, "paid_key").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn antigravity_below_1_5_32_cannot_prove_subscription_billing() {
    refuses_antigravity(AgyRefused::OldVersion, "antigravity_version").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn antigravity_with_unknown_version_cannot_prove_subscription_billing() {
    refuses_antigravity(AgyRefused::UnknownVersion, "antigravity_version").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn antigravity_with_credits_on_does_not_start_automatically() {
    refuses_antigravity(AgyRefused::Credits, "metered").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn antigravity_with_unreadable_settings_does_not_start_automatically() {
    refuses_antigravity(AgyRefused::Settings, "antigravity_settings").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn antigravity_with_google_cloud_does_not_start_automatically() {
    refuses_antigravity(AgyRefused::GoogleCloud, "antigravity_adc").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn antigravity_does_not_take_a_stored_reading_when_this_start_gets_no_reply() {
    refuses_antigravity(AgyRefused::NoReply, "antigravity_subscription_unverified").await;
}

async fn start_agy(owner: &mut Client, project: &str, account: &Account) -> Value {
    let started = owner.mutation("agent.start", json!({
        "project_id":project, "role":{"key":"worker","title":"worker"}, "client":"antigravity",
        "account_id":account.id, "cwd":{"kind":"project"}, "control":{"set":"worker"}, "prompt":"Count the rows"
    }), Uuid::now_v7()).await;
    assert_account(ok(&started), account);
    ok(&started)["terminal"].clone()
}

async fn fail_agy_check(owner: &mut Client, account: &Account, failed: &AtomicUsize) {
    failed.store(1, Ordering::Release);
    check(owner, account).await;
    assert_eq!(failed.load(Ordering::Acquire), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_agy_check_does_not_stop_or_move_a_running_agent() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let (account, failed, launches) = agy(&core, &mut owner).await;
    let project = core.project("team");
    let terminal = start_agy(&mut owner, &project, &account).await;
    let pid = launches.recv_timeout(BOUND).unwrap();
    let session = Uuid::now_v7().to_string();
    for event in ["SessionStart", "PreInvocation"] {
        let payload = json!({"conversationId": session, "rootConversationId":session});
        let report = serde_json::from_value(json!({
            "terminal_id":terminal["id"], "generation":terminal["generation"],
            "source":"antigravity_hook", "event":event, "payload_bytes":payload.to_string().len(),
            "payload":payload, "truncated":false
        }))
        .unwrap();
        let service = core.service();
        let outcome = service.pty.adapter_report(&service, &report, None);
        assert!(
            matches!(outcome, crate::agents::ReportOutcome::Accepted),
            "{event}"
        );
    }
    fail_agy_check(&mut owner, &account, &failed).await;
    still_running(&core, &account, &terminal, pid);
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_agy_check_leaves_room_for_the_next_start() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let (account, failed, launches) = agy(&core, &mut owner).await;
    let project = core.project("team");
    let ceiling = owner
        .req(
            "account.update",
            json!({
                "account_id":account.id, "limit_ceiling_percent":80
            }),
        )
        .await;
    assert_eq!(ok(&ceiling)["account"]["limit_ceiling_percent"], 80);
    fail_agy_check(&mut owner, &account, &failed).await;
    let terminal = start_agy(&mut owner, &project, &account).await;
    let pid = launches.recv_timeout(BOUND).unwrap();
    assert!(terminal_generation(&core, &terminal, 1).is_some());
    assert!(core.machine.identity_of(pid).is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_agy_reads_for_start_wait_for_the_next_interval() {
    let core = Core::start_with_config(FakeContainment::Cgroup, "reading_min_interval_ms = 2000\n");
    let mut owner = core.owner().await;
    let (account, failed, launches) = agy(&core, &mut owner).await;
    let ceiling = owner
        .req(
            "account.update",
            json!({
                "account_id":account.id, "limit_ceiling_percent":80
            }),
        )
        .await;
    assert_eq!(ok(&ceiling)["account"]["limit_ceiling_percent"], 80);
    // Without a reading the start gate must ask once before refusing the launch.
    let removed = core.db().execute(
        "DELETE FROM account_readings WHERE account_id=?1",
        [&account.id],
    );
    assert_eq!(removed.unwrap(), 1);
    failed.store(1, Ordering::Release);
    let service = core.service();
    let check_start = || {
        let refusal = service
            .check_start_gates(&account.id, None, crate::accounts::gate::Gates::Strict)
            .unwrap_err();
        assert_eq!(refusal.details["reason"], "ceiling_unknown");
    };
    tokio::time::sleep(Duration::from_secs(2)).await;
    check_start();
    assert_eq!(failed.load(Ordering::Acquire), 2);
    check_start();
    assert_eq!(
        failed.load(Ordering::Acquire),
        2,
        "a second start ran agy inside the interval"
    );
    tokio::time::sleep(Duration::from_secs(2)).await;
    check_start();
    assert_eq!(failed.load(Ordering::Acquire), 3);
    assert!(launches.try_recv().is_err());
}
