//! A manual check between a fresh reading and the next gate or start.
use super::*;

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

fn agy_usage() -> Vec<u8> {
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
async fn agy(core: &Core, owner: &mut Client) -> (Account, Arc<AtomicUsize>, mpsc::Receiver<u32>) {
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
        "client":"antigravity", "kind":"subscription", "path":home, "label":"agy-one", "overage":"none"
    }), Uuid::now_v7()).await;
    let account = Account::from_response(&registration, AccountClient::Antigravity);
    (account, failed, receive)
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

/// Fills the windows of one model group. The answers of the client fail from here on, so this
/// reading stands.
fn fill_group(core: &Core, account: &Account, failed: &AtomicUsize, group: &str) {
    failed.store(1, Ordering::Release);
    let store = core.service().store_handle().unwrap();
    let _held = store.lock().unwrap();
    let query = "SELECT reading FROM account_readings WHERE account_id = ?1";
    let reading: String = core
        .db()
        .query_row(query, [&account.id], |row| row.get(0))
        .unwrap();
    let mut reading: Value = serde_json::from_str(&reading).unwrap();
    let mut filled = 0;
    for window in reading["windows"].as_array_mut().unwrap() {
        if window["name"].as_str().unwrap().starts_with(group) {
            window["used_percent"] = json!(100);
            window["reached"] = json!(true);
            filled += 1;
        }
    }
    assert_eq!(filled, 2, "{reading}");
    reading["verdict"] = json!("full");
    reading["read_at"] = json!(timestamp(now()));
    let stored = core.db().execute(
        "UPDATE account_readings SET reading = ?2, read_at = ?3 WHERE account_id = ?1",
        params![account.id, reading.to_string(), now()],
    );
    assert_eq!(stored.unwrap(), 1);
}

/// Event: one group of Antigravity's models is used up, and a person starts an agent on a model of
/// the other in a project whose plan has the account (docs/contracts/accounts.md 4.4).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_used_up_group_of_antigravity_holds_its_own_models_alone() {
    const GEMINI: &str = "gemini-4-neon-high";
    const HOSTED: &str = "claude-opus-5-5-high";
    let mut seen = Vec::new();
    for full in [None, Some("Gemini Models."), Some("Claude and GPT models.")] {
        let core = Core::start(FakeContainment::Cgroup);
        let mut owner = core.owner().await;
        let (account, failed, launches) = agy(&core, &mut owner).await;
        let project = core.project("team");
        plan(&core, &project, &[(&account, None)], &[], false);
        if let Some(group) = full {
            fill_group(&core, &account, &failed, group);
        }
        for (key, model) in [("gemini", GEMINI), ("hosted", HOSTED)] {
            let args = json!({"project_id":project, "role":{"key":key,"title":key},
                "client":"antigravity", "account_id":account.id, "model":model,
                "cwd":{"kind":"project"}, "control":{"set":"worker"}, "prompt":"Count the rows"});
            let answer = owner.mutation("agent.start", args, Uuid::now_v7()).await;
            println!("full: {full:?}, model: {model}, answer: {answer}");
            let said = if answer["ok"] == true {
                launches.recv_timeout(BOUND).unwrap();
                json!("started")
            } else {
                answer["error"]["details"]["reason"].clone()
            };
            seen.push((full, model, said));
        }
        assert!(launches.try_recv().is_err(), "nothing else runs");
    }
    let expected = [
        (None, GEMINI, "started"),
        (None, HOSTED, "started"),
        (Some("Gemini Models."), GEMINI, "vendor_limit_reached"),
        (Some("Gemini Models."), HOSTED, "started"),
        (Some("Claude and GPT models."), GEMINI, "started"),
        (
            Some("Claude and GPT models."),
            HOSTED,
            "vendor_limit_reached",
        ),
    ];
    assert_eq!(
        seen,
        expected.map(|(full, model, said)| (full, model, json!(said)))
    );
}

/// Event: the Gemini group is used up, and something holds a start on a Claude model all the same:
/// the person's own ceiling, which counts both groups, or a model that adehq cannot place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ceiling_counts_both_groups_and_an_unknown_model_is_held_by_either() {
    const HOSTED: &str = "claude-opus-5-5-high";
    for (ceiling, model, reason) in [
        (Some(80), Some(HOSTED), "ceiling_reached"),
        (None, Some("my-own-model"), "vendor_limit_reached"),
        (None, None, "vendor_limit_reached"),
    ] {
        let core = Core::start(FakeContainment::Cgroup);
        let mut owner = core.owner().await;
        let (account, failed, launches) = agy(&core, &mut owner).await;
        let project = core.project("team");
        plan(&core, &project, &[(&account, None)], &[], false);
        if let Some(ceiling) = ceiling {
            let args = json!({"account_id":account.id, "limit_ceiling_percent":ceiling});
            ok(&owner.req("account.update", args).await);
        }
        fill_group(&core, &account, &failed, "Gemini Models.");
        let mut args = json!({"project_id":project, "role":{"key":"worker","title":"worker"},
            "client":"antigravity", "account_id":account.id, "cwd":{"kind":"project"},
            "control":{"set":"worker"}, "prompt":"Count the rows"});
        if let Some(model) = model {
            args["model"] = json!(model);
        }
        let answer = owner.mutation("agent.start", args, Uuid::now_v7()).await;
        assert_eq!(
            answer["error"]["details"]["reason"], reason,
            "{model:?}: {answer}"
        );
        let window = &answer["error"]["details"]["window"];
        assert_eq!(window, "Gemini Models.weekly", "{answer}");
        assert!(launches.try_recv().is_err());
    }
}
