use super::*;

const MODEL: &str = "gemini-4-neon-high";

struct Vendor {
    models: Arc<AtomicUsize>,
    questions: Arc<AtomicUsize>,
    silent: Arc<AtomicBool>,
    version_silent: Arc<AtomicBool>,
    launches: mpsc::Receiver<(Value, Launch)>,
}

impl Vendor {
    fn install(core: &Core) -> Self {
        let models = Arc::new(AtomicUsize::new(0));
        let questions = Arc::new(AtomicUsize::new(0));
        let silent = Arc::new(AtomicBool::new(false));
        let version_silent = Arc::new(AtomicBool::new(false));
        let no_version = version_silent.clone();
        let reads = models.clone();
        let usage_calls = questions.clone();
        let unanswered = silent.clone();
        let (sent, launches) = mpsc::channel();
        core.machine.register_program(
            core.root.path().join("bin/agy"),
            Arc::new(move |ctx: ProcCtx, args| {
                if args == ["--version"] {
                    if no_version.load(Ordering::Acquire) {
                        ctx.exit(1);
                    } else {
                        ctx.write_out(b"1.5.32\n").unwrap();
                    }
                } else if args == ["usage", "--json"] {
                    usage_calls.fetch_add(1, Ordering::AcqRel);
                    if unanswered.load(Ordering::Acquire) {
                        ctx.exit(1);
                    } else {
                        ctx.write_out(&agy_usage()).unwrap();
                    }
                } else if args == ["--output-format", "json", "models"] {
                    reads.fetch_add(1, Ordering::AcqRel);
                    let answer = json!({"status":"SUCCESS", "num_turns":0,
                    "usage":{"total_tokens":0}, "command":{"name":"models","data":{"models":[
                        {"id":MODEL,"label":"Gemini 4 Neon High"}
                    ]}}});
                    ctx.write_out(answer.to_string().as_bytes()).unwrap();
                } else {
                    let settings = args
                        .windows(2)
                        .find(|pair| pair[0] == "--settings")
                        .map(|pair| fs::read(&pair[1]).unwrap())
                        .map(|bytes| serde_json::from_slice(&bytes).unwrap())
                        .unwrap_or(Value::Null);
                    let launch = Launch {
                        pid: ctx.pid(),
                        env: ctx.environment().clone(),
                        session: String::new(),
                        args: args.to_vec(),
                        input_bytes: Arc::new(AtomicUsize::new(0)),
                    };
                    sent.send((settings, launch)).unwrap();
                    while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                        ctx.next_event(true, BOUND)
                    {}
                }
            }),
        );
        Self {
            models,
            questions,
            silent,
            version_silent,
            launches,
        }
    }

    fn pinned(&self) {
        let (settings, _) = self.launches.recv_timeout(BOUND).unwrap();
        assert_eq!(settings["useG1Credits"], false, "{settings}");
        assert_eq!(settings["modelProvider"], "", "{settings}");
    }
}

fn antigravity_first(core: &Core) {
    keep_model::policy(core, |policy| {
        let order = json!([
            {"client":"antigravity","model":MODEL,"tier":3,"effort":null},
            {"client":"claude_code","model":"claude-sonnet-5-5","tier":3,"effort":"high"}
        ]);
        policy["kinds"]["research"] = order.clone();
        policy["kinds"]["implementation"] = order;
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_for_antigravity_keeps_the_named_refusal_when_claude_has_room() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (account, _, _) = agy(&core, &mut owner).await;
    let vendor = Vendor::install(&core);
    let claude =
        Account::register(&core, &mut owner, "other", AccountClient::ClaudeCode, false).await;
    claude.reading(&core, 20, now() + FIVE_HOURS);
    antigravity_first(&core);
    plan(
        &core,
        &project,
        &[(&account, None), (&claude, None)],
        &[],
        false,
    );

    let mut start_args = json!({
        "project_id":project,"role":{"key":"worker","title":"worker"},
        "client":"antigravity", "account_id":account.id,"cwd":{"kind":"project"},
        "control":{"set":"worker"},"prompt":"Count the rows"
    });
    let first = owner
        .mutation("agent.start", start_args.clone(), Uuid::now_v7())
        .await;
    let first = ok(&first);
    vendor.launches.recv_timeout(BOUND).unwrap();
    let stopped = owner
        .mutation("agent.stop", stop(first), Uuid::now_v7())
        .await;
    ok(&stopped);
    vendor.silent.store(true, Ordering::Release);

    start_args["role"] = json!({"key":"other-worker","title":"other-worker"});
    let args = start_args.as_object_mut().unwrap();
    args.remove("account_id");
    args.remove("client");
    args.insert("by_plan".into(), json!(true));
    args.insert("expect_account_id".into(), json!(account.id));
    let relaunch = json!({
        "role_id":first["role"]["id"],"expect_generation":1,"grace_ms":0,
        "session":"new","by_plan":true,"expect_account_id":account.id
    });
    for (op, args) in [("agent.start", start_args), ("agent.relaunch", relaunch)] {
        let declined = owner.mutation(op, args, Uuid::now_v7()).await;
        assert_eq!(
            declined["error"]["details"]["reason"], "antigravity_subscription_unverified",
            "{op}: {declined}"
        );
        assert_eq!(
            declined["error"]["details"]["account_id"], account.id,
            "{declined}"
        );
        assert!(vendor.launches.try_recv().is_err());
        assert_no_launch(&core);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cold_antigravity_relaunch_reads_models_and_pins_credits_off() {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (account, _, _) = agy(&core, &mut owner).await;
    let vendor = Vendor::install(&core);
    antigravity_first(&core);
    plan(&core, &project, &[(&account, None)], &[], false);
    let first = owner
        .mutation(
            "agent.start",
            json!({
                "project_id":project,"role":{"key":"worker","title":"worker"},
                "client":"antigravity","account_id":account.id,"model":MODEL,
                "cwd":{"kind":"project"},"control":{"set":"worker"},"prompt":"Count the rows"
            }),
            Uuid::now_v7(),
        )
        .await;
    let first = ok(&first);
    vendor.launches.recv_timeout(BOUND).unwrap();
    ok(&owner
        .mutation("agent.stop", stop(first), Uuid::now_v7())
        .await);
    core.restart();
    let mut owner = core.owner().await;
    assert_eq!(vendor.models.load(Ordering::Acquire), 0);
    let second = owner
        .mutation(
            "agent.relaunch",
            json!({
                "role_id":first["role"]["id"],"expect_generation":1,"grace_ms":0,
                "session":"new","by_plan":true,"client":"antigravity","model":MODEL
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(vendor.models.load(Ordering::Acquire), 1, "{second}");
    let second = ok(&second);
    assert_account(second, &account);
    vendor.pinned();

    // Resuming the original account returns before the picker that can also read a model list.
    super::super::unseen_payer::has_a_session(&core, &account, &second["terminal"]).await;
    ok(&owner
        .mutation("agent.stop", stop(second), Uuid::now_v7())
        .await);
    age_antigravity_reading(&core, &account);
    core.restart();
    let mut owner = core.owner().await;
    let resumed = owner
        .mutation(
            "agent.relaunch",
            json!({
                "role_id":second["role"]["id"],"expect_generation":2,"grace_ms":0,
                "session":"resume","by_plan":true
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(vendor.models.load(Ordering::Acquire), 2, "{resumed}");
    assert_account(ok(&resumed), &account);
    vendor.pinned();
}

struct CrossClient {
    project: String,
    claude: Account,
    antigravity: Account,
    vendor: Vendor,
    started: Value,
    launch: Launch,
}

impl CrossClient {
    async fn start(core: &Core, owner: &mut Client) -> Self {
        let team = Self::start_before_idle(core, owner).await;
        let terminal = &team.started["terminal"];
        let mut peer = verified_claude(core, terminal, &team.launch, false).await;
        idle(core, &mut peer, terminal, &team.launch).await;
        team
    }

    async fn start_before_idle(core: &Core, owner: &mut Client) -> Self {
        core.service().pty.test_queue_turn_gates();
        pack_git(core, true);
        let project = core.project("team");
        let claude =
            Account::register(core, owner, "claude", AccountClient::ClaudeCode, false).await;
        claude.reading(core, 20, now() + FIVE_HOURS);
        let (antigravity, _, _) = agy(core, owner).await;
        let vendor = Vendor::install(core);
        antigravity_first(core);
        plan(core, &project, &[(&claude, None)], &[&antigravity], true);
        let started = ok(&owner
            .mutation(
                "agent.start",
                json!({
                    "project_id":project, "role":{"key":"worker","title":"worker"},
                    "client":"claude_code", "account_id":claude.id,
                    "cwd":{"kind":"project"}, "control":{"set":"worker"}
                }),
                Uuid::now_v7(),
            )
            .await)
        .clone();
        assert_account(&started, &claude);
        let launch = last_launch(core);
        Self {
            project,
            claude,
            antigravity,
            vendor,
            started,
            launch,
        }
    }

    fn reaches_limit(&self, core: &Core) {
        self.claude.reading(core, 100, now() + FIVE_HOURS);
        check_gates(core, &self.project);
    }

    async fn replacement(&self, owner: &mut Client) -> Value {
        owner
            .mutation(
                "agent.relaunch",
                json!({
                    "role_id":self.started["role"]["id"],"expect_generation":1,"grace_ms":0,
                    "by_plan":true,"client":"antigravity","model":MODEL,
                    "session":"new","expect_account_id":self.antigravity.id,
                    "handover":{"note":"skip","confirm":false}
                }),
                Uuid::now_v7(),
            )
            .await
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_new_session_reads_cold_antigravity_models_on_an_all_accounts_plan() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let team = CrossClient::start_before_idle(&core, &mut owner).await;
    let (_, process) = core
        .launch(&mut owner, &team.project, &team.claude.id, "pm", "pm")
        .await;
    let (mut pm, _) = core.capability(&process).await;
    all_accounts::works_on_all(&core, &team.project);
    assert_eq!(team.vendor.models.load(Ordering::Acquire), 0);

    let reply = pm
        .mutation(
            "agent.relaunch",
            json!({
                "role_id":team.started["role"]["id"],"expect_generation":1,"grace_ms":0,
                "session":"new","client":"antigravity","model":MODEL
            }),
            Uuid::now_v7(),
        )
        .await;

    assert_eq!(reply["ok"], true, "cold plan restart: {reply}");
    assert_account(ok(&reply), &team.antigravity);
    assert!(team.vendor.models.load(Ordering::Acquire) > 0);
    team.vendor.pinned();
}

enum PreflightRefusal {
    Silence,
    Credits,
    ChangedSignIn,
}

async fn refuses_antigravity_preflight(refusal: PreflightRefusal) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let team = CrossClient::start_before_idle(&core, &mut owner).await;
    let (_, process) = core
        .launch(&mut owner, &team.project, &team.claude.id, "pm", "pm")
        .await;
    let (mut pm, _) = core.capability(&process).await;
    all_accounts::works_on_all(&core, &team.project);
    let questions = team.vendor.questions.load(Ordering::Acquire);
    match refusal {
        PreflightRefusal::Silence => team.vendor.silent.store(true, Ordering::Release),
        PreflightRefusal::Credits => credits_on(&team.antigravity),
        PreflightRefusal::ChangedSignIn => {
            let path = core.db().path().unwrap().to_owned();
            let id = team.antigravity.id.clone();
            crate::pick::after_choice::set(&team.project, move |account| {
                assert_eq!(account, id);
                let db = rusqlite::Connection::open(path).unwrap();
                db.busy_timeout(BOUND).unwrap();
                let changed = db
                    .execute(
                        "UPDATE accounts SET sign_in = json_set(sign_in, '$.checked_at', ?1)
                         WHERE id = ?2",
                        params![timestamp(now() + 1_000), id],
                    )
                    .unwrap();
                assert_eq!(changed, 1);
            });
        }
    }
    let original = core.machine.identity_of(team.launch.pid).unwrap();
    let reply = pm
        .mutation(
            "agent.relaunch",
            json!({
                "role_id":team.started["role"]["id"],"expect_generation":1,"grace_ms":0,
                "session":"new","client":"antigravity","model":MODEL
            }),
            Uuid::now_v7(),
        )
        .await;

    let details = &reply["error"]["details"];
    if matches!(refusal, PreflightRefusal::Credits) {
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(
            details["reason"] == "metered"
                || details["candidates"].as_array().is_some_and(|rows| {
                    rows.iter().any(|row| {
                        row["account_id"] == team.antigravity.id
                            && row["reasons"].as_array().is_some_and(|reasons| {
                                reasons.iter().any(|reason| reason == "metered")
                            })
                    })
                }),
            "{reply}"
        );
    } else if matches!(refusal, PreflightRefusal::ChangedSignIn) {
        assert_eq!(reply["error"]["code"], "conflict", "{reply}");
        assert_eq!(details["reason"], "pick_state_changed", "{reply}");
        assert_eq!(reply["error"]["retryable"], true, "{reply}");
        assert_eq!(
            reply["error"]["message"],
            "The account's sign-in was checked again during this start. Nothing was started; try again now.",
            "{reply}"
        );
    } else {
        assert_eq!(reply["error"]["code"], "account_unusable", "{reply}");
        assert_eq!(
            details["reason"], "antigravity_subscription_unverified",
            "{reply}"
        );
    }
    assert_eq!(team.vendor.questions.load(Ordering::Acquire), questions + 1);
    assert_eq!(core.machine.identity_of(team.launch.pid), Some(original));
    assert!(terminal_generation(&core, &team.started["terminal"], 1).is_some());
    assert!(team.vendor.launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_planned_antigravity_relaunch_asks_a_silent_payer_once() {
    refuses_antigravity_preflight(PreflightRefusal::Silence).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_planned_antigravity_relaunch_refuses_credits_on() {
    refuses_antigravity_preflight(PreflightRefusal::Credits).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agents_planned_antigravity_relaunch_refuses_a_new_sign_in_after_the_proof() {
    refuses_antigravity_preflight(PreflightRefusal::ChangedSignIn).await;
}

async fn an_agents_relaunch_to_saved_antigravity(silent: bool) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let team = CrossClient::start_before_idle(&core, &mut owner).await;
    let (_, process) = core
        .launch(&mut owner, &team.project, &team.claude.id, "pm", "pm")
        .await;
    let (mut pm, _) = core.capability(&process).await;
    let role = team.started["role"]["id"].as_str().unwrap();
    let binding = crate::wire::accounts::AccountBinding {
        client: AccountClient::Antigravity,
        account_id: team.antigravity.id.clone(),
        resolved_by: crate::wire::accounts::ResolvedBy::Explicit,
    };
    core.service()
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .apply(&[crate::store::Change::ChooseRoleAccount {
            role,
            binding: &binding,
        }])
        .unwrap();
    team.vendor.silent.store(silent, Ordering::Release);
    let original = core.machine.identity_of(team.launch.pid).unwrap();

    let reply = pm
        .mutation(
            "agent.relaunch",
            json!({"role_id":role,"expect_generation":1,"grace_ms":0,"session":"new"}),
            Uuid::now_v7(),
        )
        .await;

    if silent {
        assert_eq!(
            reply["error"]["code"], "approval_required",
            "saved account payer question: {reply}"
        );
        let reasons = reply["error"]["details"]["reasons"].as_array().unwrap();
        assert!(reasons.contains(&json!("payer_unknown")), "{reply}");
        let approvals = owner
            .req("control.approval.list", json!({"project_id":team.project}))
            .await;
        assert!(
            ok(&approvals)["approvals"]
                .as_array()
                .unwrap()
                .iter()
                .any(
                    |card| card["id"] == reply["error"]["details"]["approval_id"]
                        && card["state"] == "pending"
                        && card["subject"]["terms"]["account_id"] == team.antigravity.id
                )
        );
        assert_eq!(core.machine.identity_of(team.launch.pid), Some(original));
        assert!(terminal_generation(&core, &team.started["terminal"], 1).is_some());
        assert!(team.vendor.launches.try_recv().is_err());
    } else {
        assert_eq!(reply["ok"], true, "proved saved account: {reply}");
        assert_account(ok(&reply), &team.antigravity);
        team.vendor.pinned();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_relaunches_on_the_proved_saved_account_of_another_client() {
    an_agents_relaunch_to_saved_antigravity(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_asks_about_the_saved_account_before_stopping_the_running_client() {
    an_agents_relaunch_to_saved_antigravity(true).await;
}

fn credits_on(account: &Account) {
    fs::write(
        account.home.join("settings.json"),
        r#"{"useG1Credits":true}"#,
    )
    .unwrap();
}

fn age_antigravity_reading(core: &Core, account: &Account) {
    let old = now() - 360_000;
    let aged = core
        .db()
        .execute(
            "UPDATE account_readings SET read_at = ?1, reading = json_set(reading, '$.read_at', ?2)
         WHERE account_id = ?3",
            params![old, timestamp(old), account.id],
        )
        .unwrap();
    assert_eq!(aged, 1, "age the Antigravity reading stored by the client");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_with_credits_switched_on_keeps_the_outgoing_agent_running() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let team = CrossClient::start(&core, &mut owner).await;
    plan(
        &core,
        &team.project,
        &[(&team.claude, None), (&team.antigravity, None)],
        &[],
        false,
    );
    let settings = team.antigravity.home.join("settings.json");
    let target = team.antigravity.id.clone();
    crate::pick::after_choice::set(&team.project, move |account| {
        assert_eq!(account, target);
        fs::write(settings, r#"{"useG1Credits":true}"#).unwrap();
    });

    let result = team.replacement(&mut owner).await;

    assert_eq!(result["error"]["details"]["reason"], "metered", "{result}");
    assert!(terminal_generation(&core, &team.started["terminal"], 1).is_some());
    assert!(core.machine.identity_of(team.launch.pid).is_some());
    assert!(team.vendor.launches.try_recv().is_err());
}

async fn handover_after_stop(change_credits: bool) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let team = CrossClient::start(&core, &mut owner).await;
    plan(
        &core,
        &team.project,
        &[(&team.claude, None), (&team.antigravity, None)],
        &[],
        false,
    );
    let terminal = &team.started["terminal"];
    let source = transcript(&team.launch);
    let conversation = fs::read(&source).unwrap();
    let gate = core
        .service()
        .pty
        .park_handover_pack_of(terminal["id"].as_str().unwrap());
    let wait_for_pack = gate.clone();
    let (reply, (parked, stopped, settings)) = tokio::join!(team.replacement(&mut owner), async {
        let parked = tokio::task::spawn_blocking(move || wait_for_pack.parks_within(BOUND))
            .await
            .unwrap();
        let stopped = core.machine.identity_of(team.launch.pid).is_none()
            && terminal_generation(&core, terminal, 1).is_none();
        let mut settings = Ok(());
        if parked {
            team.vendor.silent.store(true, Ordering::Release);
            if change_credits {
                settings = fs::write(
                    team.antigravity.home.join("settings.json"),
                    r#"{"useG1Credits":true}"#,
                );
            } else {
                // The person's proof lives five seconds. Finishing the pack must carry it
                // without another question to the now silent program.
                tokio::time::sleep(Duration::from_millis(5100)).await;
            }
        }
        gate.open();
        (parked, stopped, settings)
    });

    assert!(
        parked && stopped,
        "the source did not stop before the pack: {reply}"
    );
    settings.unwrap();
    if change_credits {
        assert_eq!(reply["error"]["details"]["reason"], "metered", "{reply}");
        assert_eq!(reply["error"]["details"]["account_id"], team.antigravity.id);
        assert!(team.vendor.launches.try_recv().is_err());
        assert!(terminal_generation(&core, terminal, 2).is_none());
        assert_eq!(fs::read(source).unwrap(), conversation);
    } else {
        assert_eq!(
            reply["ok"], true,
            "handover carries the press proof: {reply}"
        );
        team.vendor.pinned();
        wait("the handover committed the successor", || {
            terminal_generation(&core, terminal, 2)
        })
        .await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_keeps_the_proof_through_a_slow_stop_and_pack() {
    handover_after_stop(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_refuses_changed_credits_after_the_stop_and_keeps_the_conversation() {
    handover_after_stop(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reboot_recovers_onto_claude_when_the_antigravity_account_is_now_metered() {
    use super::super::unseen_payer::{has_a_session, the_person_starts};

    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000\nrecovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let project = core.project("team");
    pack_git(&core, true);
    let (antigravity, _, launches) = agy(&core, &mut owner).await;
    let claude = Account::register(
        &core,
        &mut owner,
        "claude",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    claude.reading(&core, 20, now() + FIVE_HOURS);
    antigravity_first(&core);
    plan(&core, &project, &[(&antigravity, None)], &[&claude], true);
    let started = the_person_starts(&mut owner, &project, &launches, (&antigravity, true)).await;
    let terminal = &started["terminal"];
    let session = has_a_session(&core, &antigravity, terminal).await;
    let transcript = antigravity
        .home
        .join("brain")
        .join(session)
        .join(".system_generated/logs/transcript.jsonl");
    let at = timestamp(now());
    let request = json!({
        "type":"USER_INPUT","source":"USER_EXPLICIT","content":"Check the build","created_at":at
    });
    let reply = json!({
        "type":"PLANNER_RESPONSE","content":"I found the failing build step","created_at":at
    });
    fs::write(transcript, format!("{request}\n{reply}\n")).unwrap();
    reboot_policy(&mut owner, &started).await;
    credits_on(&antigravity);

    core.restart();

    let recovered = last_launch(&core);
    assert_home(&recovered, &claude);
    let next = json!({"id":terminal["id"],"generation":2});
    let _peer = verified_claude(&core, &next, &recovered, false).await;
    assert!(launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_recovery_waits_for_antigravity_and_starts_with_credits_off() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_watch_ms = 200\nrecovery_retry_ms = 10\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let team = CrossClient::start(&core, &mut owner).await;
    let terminal = &team.started["terminal"];
    let recovery = owner.req("role.recovery.set", json!({
        "role_id":team.started["role"]["id"],"on_reboot":false,"on_crash":false,"on_reset":true,
        "authority":"ade","expect_revision":0
    })).await;
    ok(&recovery);
    check(&mut owner, &team.antigravity).await;
    team.vendor.silent.store(true, Ordering::Release);
    team.vendor.version_silent.store(true, Ordering::Release);
    // An updated executable has no version observation yet.
    fs::write(core.root.path().join("bin/agy"), b"updated").unwrap();
    age_antigravity_reading(&core, &team.antigravity);
    team.reaches_limit(&core);

    let deadline = Instant::now() + BOUND;
    let waiting = loop {
        let rows = owner
            .req("role.list", json!({"project_id":team.project}))
            .await;
        let worker = ok(&rows)["roles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == team.started["role"]["id"])
            .unwrap();
        let recovery = &worker["recovery"];
        if !recovery["waiting"].is_null() || Instant::now() >= deadline {
            break recovery["waiting"].clone();
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(waiting, "antigravity_subscription_unverified");
    assert!(team.vendor.launches.try_recv().is_err());
    assert!(terminal_generation(&core, terminal, 2).is_none());

    team.vendor.version_silent.store(false, Ordering::Release);
    team.vendor.silent.store(false, Ordering::Release);
    check(&mut owner, &team.antigravity).await;
    team.vendor.pinned();
    wait("the same terminal received its successor", || {
        terminal_generation(&core, terminal, 2)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paid_source_asks_antigravity_again_before_another_accounts_reset() {
    const MINUTE: i64 = 60_000;
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let team = CrossClient::start(&core, &mut owner).await;
    let third = Account::register(
        &core,
        &mut owner,
        "full-successor",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let reset = now() + 2 * 60 * MINUTE;
    third.reading(&core, 100, reset);
    plan(
        &core,
        &team.project,
        &[(&team.claude, None), (&third, None)],
        &[],
        true,
    );
    let role = &team.started["role"]["id"];
    let recovery = owner
        .req(
            "role.recovery.set",
            json!({
                "role_id":role,"on_reboot":false,"on_crash":false,"on_reset":true,
                "authority":"ade","expect_revision":0
            }),
        )
        .await;
    ok(&recovery);
    let service = core.service();
    let store = service.store_handle().unwrap();
    let episode = || {
        store
            .lock()
            .unwrap()
            .open_episode(role.as_str().unwrap())
            .unwrap()
    };
    team.reaches_limit(&core);
    let checked = wait("the source waits for its limit", || {
        crate::supervisor::duty::tick(&service);
        let row = episode()?;
        (row.wait_reason.as_deref() == Some("limit")).then_some(row.checked_at?)
    })
    .await;
    wait("the account edit can wake the recovery", || {
        (now() > checked).then_some(())
    })
    .await;

    check(&mut owner, &team.antigravity).await;
    team.vendor.silent.store(true, Ordering::Release);
    team.vendor.version_silent.store(true, Ordering::Release);
    fs::write(core.root.path().join("bin/agy"), b"updated").unwrap();
    age_antigravity_reading(&core, &team.antigravity);
    plan(
        &core,
        &team.project,
        &[(&team.claude, None), (&third, None)],
        &[&team.antigravity],
        true,
    );
    ok(&owner
        .req(
            "account.update",
            json!({"account_id": team.claude.id, "overage": "possible"}),
        )
        .await);
    let began = now();
    crate::supervisor::duty::tick(&service);
    let after = episode().expect("the recovery still waits");
    assert_eq!(
        after.wait_reason.as_deref(),
        Some("antigravity_subscription_unverified"),
        "the proof wait keeps its own reason beside a later reset: {after:?}"
    );
    assert_eq!(
        after.account_id.as_deref(),
        Some(team.antigravity.id.as_str())
    );
    assert_eq!(after.wait_due_at, Some(reset), "{after:?}");
    let next = after.due_at.expect("the next read is scheduled");
    assert!(
        (began + MINUTE..=now() + MINUTE).contains(&next),
        "{after:?}"
    );
    let response = owner
        .req("role.list", json!({"project_id": team.project}))
        .await;
    let recovery = &ok(&response)["roles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == *role)
        .expect("the stopped role is listed")["recovery"];
    assert_eq!(
        recovery["waiting"], "antigravity_subscription_unverified",
        "{recovery}"
    );
    assert!(team.vendor.launches.try_recv().is_err());
    assert!(terminal_generation(&core, &team.started["terminal"], 2).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_limit_move_leaves_out_antigravity_with_credits_on() {
    use crate::ipc::control::tests::stop_reasons::Lead;

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let team = CrossClient::start_before_idle(&core, &mut owner).await;
    let terminal = &team.started["terminal"];
    let (lead, launch) = core
        .launch(&mut owner, &team.project, &team.claude.id, "lead", "lead")
        .await;
    let mut lead = Lead::of(&core, &team.project, &lead, &launch).await;
    let work = lead.gives(&team.started).await;
    let mut peer = verified_claude(&core, terminal, &team.launch, false).await;
    idle(&core, &mut peer, terminal, &team.launch).await;
    credits_on(&team.antigravity);
    team.reaches_limit(&core);

    let shared = core.service().store_handle().unwrap();
    let role = team.started["role"]["id"].as_str().unwrap();
    let skipped = wait("the refused move records the account it considered", || {
        let pick = shared
            .lock()
            .unwrap()
            .last_pick(&team.project, role)
            .unwrap()?;
        pick.considered
            .into_iter()
            .find(|row| row.account_id.as_deref() == Some(team.antigravity.id.as_str()))
    })
    .await;
    let metered = skipped
        .blockers
        .iter()
        .map(|reason| reason.reason.as_str())
        .find(|reason| *reason == "metered");
    assert_eq!(metered, Some("metered"), "{skipped:?}");

    let ended = wait(
        "the dispatcher hears that no account can take the work",
        || {
            let ended = work.ended(&core);
            (ended["reason"] == "no_account").then_some(ended)
        },
    )
    .await;
    assert!(ended["goes_on"].is_null(), "{ended}");
    assert!(ended["until"].is_null(), "{ended}");
    let deadline = Instant::now() + BOUND;
    let letters = loop {
        let letters = work.told(&core);
        if letters
            .iter()
            .any(|(notice, _)| notice["result"] == "no_account")
            || Instant::now() >= deadline
        {
            break letters;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let reason = letters
        .iter()
        .find(|(notice, _)| notice["result"] == "no_account")
        .and_then(|(_, text)| text.lines().next())
        .and_then(|line| line.split_once(" stopped. "))
        .map(|(_, reason)| reason);
    // ADE-1080 will give the letter the specific reason the account was skipped.
    assert_eq!(reason, Some("This account is unavailable for the move."));
    let features = [FEATURES, &["limit_goes_on"]].concat();
    let (mut window, _) = core.hello(core.owner_pid, None, &features).await;
    // The dispatcher can hear of the refusal while the move still owns the stop.
    let tab = tokio::time::timeout(BOUND, async {
        loop {
            let reply = window
                .req("terminal.list", json!({"project_id": team.project}))
                .await;
            let tab = ok(&reply)["terminals"]
                .as_array()
                .unwrap()
                .iter()
                .find(|tab| tab["id"] == terminal["id"])
                .unwrap();
            if tab.get("limit_goes_on").is_some() {
                return tab.clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the tab answers after the refused move");
    assert_eq!(tab["limit_goes_on"], false, "{tab}");
    assert!(tab["account_move_blocked"].is_null(), "{tab}");
    assert!(team.vendor.launches.try_recv().is_err());
    assert!(terminal_generation(&core, terminal, 2).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_offers_an_antigravity_charge_check_only_after_a_conflicting_program_answer() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (account, _, _) = agy(&core, &mut owner).await;
    let _vendor = Vendor::install(&core);
    antigravity_first(&core);
    plan(&core, &project, &[(&account, None)], &[], false);
    let features = [FEATURES, &["account_model_catalog", "account_plan"]].concat();
    let (mut picker, _) = core.hello(core.owner_pid, None, &features).await;
    ok(&picker
        .req(
            "account.model_options_refresh",
            json!({"client":"antigravity","account_id":account.id,"mode":"force"}),
        )
        .await);

    let choice = json!({"project_id":project,"target":"new_agent","client":"antigravity"});
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":account.id,"overage":"unknown"}),
        )
        .await);
    let preview = picker.req("account.plan.preview", choice.clone()).await;
    assert!(ok(&preview)["next"].is_null(), "{preview}");
    assert!(ok(&preview)["charge_check"].is_null(), "{preview}");

    ok(&owner
        .req(
            "account.update",
            json!({"account_id":account.id,"overage":"none"}),
        )
        .await);
    credits_on(&account);
    check(&mut owner, &account).await;
    fs::write(
        account.home.join("settings.json"),
        r#"{"useG1Credits":false}"#,
    )
    .unwrap();
    let preview = picker.req("account.plan.preview", choice).await;
    assert_eq!(
        ok(&preview)["charge_check"]["account_id"],
        account.id,
        "{preview}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_queued_review_with_approved_strictness_still_asks_the_antigravity_payer() {
    use super::super::unseen_payer::has_a_session;

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (account, _, _) = agy(&core, &mut owner).await;
    let vendor = Vendor::install(&core);
    check(&mut owner, &account).await;
    let claude = Account::register(
        &core,
        &mut owner,
        "claude",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let (lead, process) = core
        .launch(&mut owner, &project, &claude.id, "lead", "lead")
        .await;
    let (mut lead_peer, _) = core.capability(&process).await;

    let starts = |role, control| {
        json!({
            "project_id":project, "role":{"key":role,"title":role},"control":{"set":control},
            "client":"antigravity","account_id":account.id,"model":MODEL,"cwd":{"kind":"project"}
        })
    };
    let author = owner
        .mutation("agent.start", starts("author", "worker"), Uuid::now_v7())
        .await;
    let author = ok(&author);
    let (_, process) = vendor.launches.recv_timeout(BOUND).unwrap();
    has_a_session(&core, &account, &author["terminal"]).await;
    let (mut author_peer, _) = core.capability(&process).await;
    let reviewer = owner
        .mutation(
            "agent.start",
            starts("reviewer", "reviewer"),
            Uuid::now_v7(),
        )
        .await;
    let reviewer = ok(&reviewer);
    vendor.launches.recv_timeout(BOUND).unwrap();
    has_a_session(&core, &account, &reviewer["terminal"]).await;
    let mut args = stop(reviewer);
    args["session"] = json!("resume");
    let resumed = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
    let resumed = ok(&resumed);
    vendor.launches.recv_timeout(BOUND).unwrap();

    let created = owner
        .mutation(
            "task.create",
            json!({"project_id":project,"kind":"research","title":"Check the report"}),
            Uuid::now_v7(),
        )
        .await;
    let task = &ok(&created)["task"];
    assert_eq!(
        task["holder"]["holder"]["role_id"], lead["role"]["id"],
        "{created}"
    );
    let task = &task["id"];
    let assigned = lead_peer
        .mutation(
            "task.dispatch",
            json!({
                "task_id":task,"to":{"kind":"role","role_id":author["role"]["id"]},"purpose":"work"
            }),
            Uuid::now_v7(),
        )
        .await;
    let assignment = ok(&assigned);
    assert!(assignment["assignment_id"].is_string(), "{assigned}");
    assert_eq!(
        assignment["task"]["holder"]["holder"]["role_id"], author["role"]["id"],
        "{assigned}"
    );
    let returned = author_peer
        .mutation(
            "task.return",
            json!({
                "task_id":task,"result":"ready","summary":"Ready","report":"The report"
            }),
            Uuid::now_v7(),
        )
        .await;
    ok(&returned);

    let (_, pm) = core
        .launch(&mut owner, &project, &claude.id, "pm", "pm")
        .await;
    let (mut pm, _) = core.capability(&pm).await;

    let careful = json!({"step":"careful","by":{"kind":"owner"},"at":timestamp(now())});
    core.db()
        .execute(
            "UPDATE projects SET strictness = ?1 WHERE id = ?2",
            params![careful.to_string(), project],
        )
        .unwrap();
    // The named reviewer keeps its Antigravity account. The project's independent
    // account has no room for new work, so the same-maker exception still needs approval.
    let alternate = Account::register(
        &core,
        &mut owner,
        "review-alternate",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    alternate.reading(&core, 40, now() + FIVE_HOURS);
    plan(&core, &project, &[(&alternate, Some(0))], &[], false);
    let terminal = &resumed["terminal"];
    // The core records this marker when it starts stopping an agent after a hand-in.
    core.service()
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .put_return_stop(
            terminal["id"].as_str().unwrap(),
            terminal["generation"].as_u64().unwrap(),
            0,
        )
        .unwrap();
    let why = "No other maker is available";
    let review = lead_peer.mutation("task.dispatch", json!({
        "task_id":task,"to":{"kind":"role","role_id":reviewer["role"]["id"]},"purpose":"review",
        "same_maker":{"why":why}
    }), Uuid::now_v7()).await;
    assert!(
        ok(&review)["queued_dispatch"]["op_id"].is_string(),
        "{review}"
    );

    // Replace the synthetic return-stop marker with an ordinary stop by the project PM.
    {
        let service = core.service();
        let store = service.store_handle().unwrap();
        let _held = store.lock().unwrap();
        assert_eq!(
            core.db()
                .execute(
                    "DELETE FROM task_return_stops WHERE terminal_id = ?1 AND generation = 2",
                    [terminal["id"].as_str().unwrap()],
                )
                .unwrap(),
            1
        );
    }
    let stopped = pm
        .mutation("agent.stop", stop(resumed), Uuid::now_v7())
        .await;
    assert!(
        matches!(
            ok(&stopped)["outcome"].as_str(),
            Some("graceful" | "forced")
        ),
        "{stopped}"
    );
    let generation = core
        .service()
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .generation(terminal["id"].as_str().unwrap(), 2)
        .unwrap()
        .unwrap();
    assert_eq!(generation.state, crate::store::GenerationState::Ended);
    assert_eq!(
        generation.survivors,
        crate::wire::terminals::Survivors::None
    );
    let task_id = task.as_str().unwrap();
    let first = pending_review(
        &core,
        &mut owner,
        &project,
        (task_id, terminal),
        "strictness",
    )
    .await;
    assert_eq!(first["reasons"], json!(["strictness"]), "{first}");
    let exception = &first["subject"]["same_maker"];
    assert_eq!(exception["task_id"], *task, "{first}");
    assert_eq!(exception["vendors"], json!(["google"]), "{first}");
    assert_eq!(exception["why"], why, "{first}");
    vendor.silent.store(true, Ordering::Release);
    let yes = owner
        .req(
            "control.approval.decide",
            json!({
                "approval_id":first["id"], "decision":"approve"
            }),
        )
        .await;
    ok(&yes);

    let payer = pending_review(
        &core,
        &mut owner,
        &project,
        (task_id, terminal),
        "payer_unknown",
    )
    .await;
    assert_ne!(first["id"], payer["id"], "{payer}");
    assert_eq!(
        payer["subject"]["terms"]["account_id"], account.id,
        "{payer}"
    );
    assert!(vendor.launches.try_recv().is_err());
    assert!(terminal_generation(&core, &reviewer["terminal"], 3).is_none());
}

async fn pending_review(
    core: &Core,
    owner: &mut Client,
    project: &str,
    (task_id, terminal): (&str, &Value),
    reason: &str,
) -> Value {
    let until = Instant::now() + BOUND;
    loop {
        let answer = owner
            .req("control.approval.list", json!({"project_id":project}))
            .await;
        if let Some(card) = ok(&answer)["approvals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|card| {
                card["state"] == "pending"
                    && card["op"] == "task.dispatch"
                    && card["reasons"]
                        .as_array()
                        .is_some_and(|reasons| reasons.iter().any(|item| item == reason))
            })
        {
            return card.clone();
        }
        if Instant::now() >= until {
            let shared = core.service().store_handle().unwrap();
            let store = shared.lock().unwrap();
            let queued = store.task_dispatches(task_id).unwrap();
            let id = terminal["id"].as_str().unwrap();
            let current = store.terminal(id).unwrap();
            let generation = store
                .generation(id, terminal["generation"].as_u64().unwrap())
                .unwrap();
            let generation = generation.map(|row| (row.n, row.state, row.survivors));
            let current = current.map(|row| (row.generation, row.state));
            drop(store);
            panic!(
                "waiting for {reason}: {answer}; dispatches {queued:?}; reviewer generation {generation:?}, current {current:?}"
            );
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

mod gate_proof;
mod preflight_order;
