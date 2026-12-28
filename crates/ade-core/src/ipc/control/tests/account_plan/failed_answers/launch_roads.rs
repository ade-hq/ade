use super::*;

const MODEL: &str = "gemini-4-neon-high";

struct Vendor {
    models: Arc<AtomicUsize>,
    silent: Arc<AtomicBool>,
    version_silent: Arc<AtomicBool>,
    launches: mpsc::Receiver<(Value, Launch)>,
}

impl Vendor {
    fn install(core: &Core) -> Self {
        let models = Arc::new(AtomicUsize::new(0));
        let silent = Arc::new(AtomicBool::new(false));
        let version_silent = Arc::new(AtomicBool::new(false));
        let no_version = version_silent.clone();
        let reads = models.clone();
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
async fn a_named_antigravity_handover_carries_the_version_into_successor_settings() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let team = CrossClient::start(&core, &mut owner).await;
    check(&mut owner, &team.antigravity).await;
    let reply = owner
        .mutation(
            "agent.relaunch",
            json!({
                "role_id":team.started["role"]["id"],"expect_generation":1,"grace_ms":0,
                "session":"new","client":"antigravity","model":MODEL,
                "account_id":team.antigravity.id,"handover":{"note":"skip","confirm":false}
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_account(ok(&reply), &team.antigravity);
    let (settings, launch) = team
        .vendor
        .launches
        .recv_timeout(BOUND)
        .expect("the named Antigravity successor did not launch");
    assert!(
        launch.args.iter().any(|arg| arg == "--settings"),
        "the Antigravity successor lost its versioned settings: {:?}",
        launch.args
    );
    assert_eq!(settings["modelProvider"], "", "{settings}");
    assert_eq!(settings["statusLine"]["type"], "command", "{settings}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_now_of_another_agent_finishes_while_a_handover_waits_for_codex() {
    stop_during_handover_question(Some(false)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_the_outgoing_agent_during_the_question_prevents_handover_admission() {
    stop_during_handover_question(Some(true)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_hold_during_a_handover_question_does_not_reopen_a_stopped_agent() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let team = CrossClient::start(&core, &mut owner).await;
    let role = team.started["role"]["id"].as_str().unwrap();
    let terminal = &team.started["terminal"];
    let args = json!({"role_id":role,"client_chosen":false});
    ok(&owner.req("role.set_profile", args).await);
    plan(
        &core,
        &team.project,
        &[(&team.antigravity, None)],
        &[&team.claude],
        false,
    );

    let (asked, question) = tokio::sync::oneshot::channel();
    let (release, held) = mpsc::channel();
    let first_version = Mutex::new(Some((asked, held)));
    core.machine.register_program(
        core.root.path().join("bin/agy"),
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                if ctx
                    .environment()
                    .get(OsStr::new("ADE_PROJECT_ID"))
                    .is_some()
                {
                    let first = first_version.lock().unwrap().take();
                    if let Some((asked, held)) = first {
                        let _ = asked.send(ctx.pid());
                        if held.recv_timeout(BOUND).is_err() {
                            return;
                        }
                    }
                }
                let _ = ctx.write_out(b"1.5.32\n");
            } else if args == ["usage", "--json"] {
                let _ = ctx.write_out(&agy_usage());
            } else if args == ["--output-format", "json", "models"] {
                let answer = json!({"status":"SUCCESS", "num_turns":0,
                "usage":{"total_tokens":0}, "command":{"name":"models","data":{"models":[
                    {"id":MODEL,"label":"Gemini 4 Neon High"}
                ]}}});
                let _ = ctx.write_out(answer.to_string().as_bytes());
            } else {
                panic!("the account on hold was launched: {args:?}");
            }
        }),
    );
    let mut stopper = core.owner().await;
    let mut stop_args = stop(&team.started);
    stop_args["stop_now"] = json!(true);
    let replacement = json!({
        "role_id":role,"expect_generation":1,"grace_ms":0,"session":"new","by_plan":true,
        "handover":{"note":"skip","confirm":false}
    });
    let store = holds::store(&core);
    let until = now() + FIVE_HOURS;
    let (reply, (stopped, answered_while_held)) = tokio::join!(
        owner.mutation("agent.relaunch", replacement, Uuid::now_v7()),
        async {
            let pid = tokio::time::timeout(BOUND, question)
                .await
                .expect("the handover did not ask Antigravity for its version")
                .unwrap();
            let stopped = stopper
                .mutation("agent.stop", stop_args, Uuid::now_v7())
                .await;
            holds::write_hold(&store, &team.antigravity.id, until);
            let waiting = core.machine.identity_of(pid).is_some();
            let released = release.send(()).is_ok();
            (stopped, waiting && released)
        }
    );

    ok(&stopped);
    assert!(
        answered_while_held,
        "Stop and the hold must precede the version answer"
    );
    assert!(core.machine.identity_of(team.launch.pid).is_none());
    assert!(
        store
            .lock()
            .unwrap()
            .latest_handover(role)
            .unwrap()
            .is_none()
            && terminal_generation(&core, terminal, 2).is_none()
            && core.launches.try_recv().is_err(),
        "the hold retried the handover after Stop: {reply}"
    );
    assert_eq!(reply["error"]["code"], "conflict", "{reply}");
    assert_eq!(reply["error"]["retryable"], true, "{reply}");
    assert_eq!(
        reply["error"]["details"]["reason"], "pick_state_changed",
        "{reply}"
    );
    assert_eq!(reply["error"]["details"]["account_id"], team.antigravity.id);
    assert_eq!(reply["error"]["details"]["until"], timestamp(until));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_question_timeout_keeps_the_outgoing_agent() {
    stop_during_handover_question(None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_timeout_for_a_stopped_agent_uses_the_short_refusal() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let team = CrossClient::start(&core, &mut owner).await;
    check(&mut owner, &team.antigravity).await;
    let mut stop_now = stop(&team.started);
    stop_now["stop_now"] = json!(true);
    ok(&owner.mutation("agent.stop", stop_now, Uuid::now_v7()).await);
    assert!(terminal_generation(&core, &team.started["terminal"], 1).is_none());

    let questions = hold_handover_antigravity_version(&core);
    let service = core.service();
    service.pty.test_handover_question_ms(1500);
    let reply = owner
        .mutation(
            "agent.relaunch",
            json!({
                "role_id":team.started["role"]["id"],"expect_generation":1,"grace_ms":0,
                "session":"new","client":"antigravity","model":MODEL,
                "account_id":team.antigravity.id,"handover":{"note":"skip","confirm":false}
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(questions.load(Ordering::Acquire), 1, "{reply}");
    let error = &reply["error"];
    assert_eq!(error["code"], "timeout", "{reply}");
    assert_eq!(error["retryable"], true, "{reply}");
    assert_eq!(error["details"]["outgoing_running"], false, "{reply}");
    assert_eq!(
        error["message"],
        "Antigravity is not responding, so the replacement was not started. Try again.",
    );
    assert!(terminal_generation(&core, &team.started["terminal"], 2).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_waits_between_handover_questions_and_notifies_once_for_the_program() {
    const MINUTE: i64 = 60_000;
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let team = CrossClient::start(&core, &mut owner).await;
    check(&mut owner, &team.antigravity).await;
    let (second, second_launch) = core
        .launch(
            &mut owner,
            &team.project,
            &team.claude.id,
            "second",
            "worker",
        )
        .await;
    let mut peer = verified_claude(&core, &second["terminal"], &second_launch, false).await;
    idle(&core, &mut peer, &second["terminal"], &second_launch).await;
    let healthy =
        Account::register(&core, &mut owner, "ready", AccountClient::ClaudeCode, false).await;
    healthy.reading(&core, 20, now() + FIVE_HOURS);
    let ready_project = core.project("ready-team");
    let (ready, launch) = core
        .launch(&mut owner, &ready_project, &healthy.id, "ready", "worker")
        .await;
    let _peer = verified_claude(&core, &ready["terminal"], &launch, false).await;
    for agent in [&team.started, &second, &ready] {
        reboot_policy(&mut owner, agent).await;
    }
    core.restart();
    let _owner = core.owner().await;
    team.claude.reading(&core, 100, now() + FIVE_HOURS);

    let version_questions = hold_handover_antigravity_version(&core);
    let service = core.service();
    service.notifications.test_capture(&service);
    service.pty.test_handover_question_ms(1500);
    let store = service.store_handle().unwrap();
    let episode = |agent: &Value| {
        let id = agent["role"]["id"].as_str().unwrap();
        store.lock().unwrap().episode_of(id, 1).unwrap().unwrap()
    };
    let due = |agent: &Value, at: i64| {
        core.db()
            .execute(
                "UPDATE recovery_episodes SET due_at = ?2 WHERE id = ?1",
                params![episode(agent).id, at],
            )
            .unwrap();
    };
    due(&second, now() + MINUTE);
    due(&ready, now() + MINUTE);
    crate::supervisor::duty::tick(&service);
    let wait = episode(&team.started);
    assert_eq!(
        wait.wait_reason.as_deref(),
        Some("handover_unanswered_antigravity")
    );
    assert_eq!(version_questions.load(Ordering::Acquire), 1);
    assert_eq!(wait.due_at, wait.wait_started_at.map(|at| at + MINUTE));
    assert_eq!(wait.attempts, 0);
    let view = store
        .lock()
        .unwrap()
        .role_recovery_view(&wait.role_id)
        .unwrap()
        .unwrap();
    assert_eq!(view.waiting, wait.wait_reason);
    assert!(view.deadline_at.is_none());
    due(&ready, now() - 1);
    crate::supervisor::duty::tick(&service);
    assert!(terminal_generation(&core, &ready["terminal"], 2).is_some());
    assert_eq!(
        version_questions.load(Ordering::Acquire),
        1,
        "a second question went out before the minute"
    );
    assert!(service.notifications.test_desktop_notices().is_empty());

    due(&team.started, now() - 1);
    crate::supervisor::duty::tick(&service);
    assert_eq!(
        version_questions.load(Ordering::Acquire),
        2,
        "a question goes out at the first retry"
    );
    let repeat = episode(&team.started);
    assert!(repeat.due_at.unwrap() > now() + 4 * MINUTE);
    assert!(service.notifications.test_desktop_notices().is_empty());

    due(&second, now() - 1);
    crate::supervisor::duty::tick(&service);
    assert_eq!(episode(&second).wait_reason, wait.wait_reason);
    assert_eq!(version_questions.load(Ordering::Acquire), 3);
    core.db()
        .execute(
            "UPDATE recovery_episodes SET wait_started_at = ?2 WHERE id = ?1",
            params![wait.id, now() - 30 * MINUTE],
        )
        .unwrap();
    crate::supervisor::duty::tick(&service);
    crate::supervisor::duty::tick(&service);
    let notices = service.notifications.test_desktop_notices();
    assert_eq!(
        notices.len(),
        1,
        "one notice for both agents waiting for Antigravity"
    );
    assert_eq!(notices[0].title, "Agents waiting: 2");
    assert_eq!(
        notices[0].text,
        "Antigravity has not responded for half an hour. adehq will ask again. Check whether the program opens in a terminal.",
    );
    assert!(episode(&team.started).notified_at.is_some());
    assert!(episode(&second).notified_at.is_some());

    let mut owner = core.owner().await;
    ok(&owner
        .req(
            "role.recovery.set",
            json!({
                "role_id":team.started["role"]["id"], "on_reboot":false, "on_reset":false,
                "on_crash":false, "authority":"ade", "expect_revision":wait.revision,
            }),
        )
        .await);
    assert!(episode(&team.started).closed_at.is_some());
    core.db()
        .execute(
            "UPDATE recovery_episodes SET wait_started_at = ?2 WHERE id = ?1",
            params![episode(&second).id, now() - 30 * MINUTE],
        )
        .unwrap();
    crate::supervisor::duty::tick(&service);
    assert!(episode(&second).closed_at.is_none());
    assert_eq!(service.notifications.test_desktop_notices().len(), 1);
}

fn hold_handover_antigravity_version(core: &Core) -> Arc<AtomicUsize> {
    let version_questions = Arc::new(AtomicUsize::new(0));
    let questions = version_questions.clone();
    core.machine.register_program(
        core.root.path().join("bin/agy"),
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                if ctx
                    .environment()
                    .get(OsStr::new("ADE_PROJECT_ID"))
                    .is_some()
                {
                    questions.fetch_add(1, Ordering::AcqRel);
                    let _ = ctx.next_event(false, BOUND);
                    return;
                }
                let _ = ctx.write_out(b"1.5.32\n");
            } else if args == ["usage", "--json"] {
                let _ = ctx.write_out(&agy_usage());
            } else if args == ["--output-format", "json", "models"] {
                let answer = json!({"status":"SUCCESS", "num_turns":0,
                "usage":{"total_tokens":0}, "command":{"name":"models","data":{"models":[
                    {"id":MODEL,"label":"Gemini 4 Neon High"}
                ]}}});
                let _ = ctx.write_out(answer.to_string().as_bytes());
            }
        }),
    );
    version_questions
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn recovery_tries_claude_when_the_first_handover_program_is_silent() {
    let mut core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    core.service().pty.test_queue_turn_gates();
    let codex_runs = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    pack_git(&core, true);
    let source = Account::create_codex(&mut owner, "source").await;
    source.catalogue(&["gpt-6.2-sol"]);
    crate::ipc::control::tests::account_plan::paid_sign_in::trust_hooks(&core, &source);
    source.reading(&core, 20, now() + FIVE_HOURS);
    let (antigravity, _, _) = agy(&core, &mut owner).await;
    let _vendor = Vendor::install(&core);
    check(&mut owner, &antigravity).await;
    let claude =
        Account::register(&core, &mut owner, "spare", AccountClient::ClaudeCode, false).await;
    check(&mut owner, &claude).await;
    claude.reading(&core, 20, now() + FIVE_HOURS);
    antigravity_first(&core);
    plan(
        &core,
        &project,
        &[(&source, None), (&antigravity, None), (&claude, None)],
        &[],
        true,
    );
    let started = start_codex(&mut owner, &project, &source, "worker").await;
    let terminal = &started["terminal"];
    let launch = codex_runs.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&source, &launch);
    let rollout = source.home.join(format!(
        "sessions/2026/12/18/rollout-2026-12-18T00-00-00-{}.jsonl",
        launch.session
    ));
    let mut conversation = fs::read_to_string(&rollout).unwrap();
    for (role, kind, words) in [
        ("user", "input_text", "Check the project build"),
        ("assistant", "output_text", "The build passes."),
    ] {
        let row = json!({"type":"response_item","timestamp":timestamp(now()),
            "payload":{"type":"message","role":role,"content":[{"type":kind,"text":words}]}});
        conversation.push_str(&format!("{row}\n"));
    }
    fs::write(rollout, conversation).unwrap();
    prove_codex(&core, terminal, &launch, false).await;
    codex_notify(&mut owner, terminal, &launch.session).await;
    reboot_policy(&mut owner, &started).await;

    core.restart();
    let _owner = core.owner().await;
    source.reading(&core, 100, now() + FIVE_HOURS);
    let questions = hold_handover_antigravity_version(&core);
    let service = core.service();
    service.pty.test_handover_question_ms(1500);
    crate::supervisor::duty::tick(&service);

    assert_eq!(
        questions.load(Ordering::Acquire),
        1,
        "Antigravity must be asked first"
    );
    assert!(
        terminal_generation(&core, terminal, 2).is_some(),
        "the silent Antigravity choice kept Claude with room from starting",
    );
    assert_home(&last_launch(&core), &claude);
}

#[derive(Clone, Copy)]
enum BeforeHandoverSpawn {
    ClaudeKey,
    CodexProvider,
    CodexPin,
    CodexStaleLimits,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_refuses_a_claude_key_set_after_admission() {
    handover_after_account_change(BeforeHandoverSpawn::ClaudeKey).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_refuses_a_codex_provider_set_after_admission() {
    handover_after_account_change(BeforeHandoverSpawn::CodexProvider).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_pins_the_codex_provider_in_the_spawned_arguments() {
    handover_after_account_change(BeforeHandoverSpawn::CodexPin).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handover_launcher_proof_does_not_skip_a_new_limits_question() {
    handover_after_account_change(BeforeHandoverSpawn::CodexStaleLimits).await;
}

async fn handover_after_account_change(change: BeforeHandoverSpawn) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let team = CrossClient::start(&core, &mut owner).await;
    let (client, model) = match change {
        BeforeHandoverSpawn::ClaudeKey => (AccountClient::ClaudeCode, "claude-sonnet-5-5"),
        _ => (AccountClient::Codex, "gpt-6.2-sol"),
    };
    let limits = Arc::new(AtomicUsize::new(0));
    let reads = limits.clone();
    let codex = fake_codex_with_requests(&core, move |_, request| {
        if request == "account/rateLimits/read" {
            reads.fetch_add(1, Ordering::AcqRel);
        }
    });
    let target = Account::register(&core, &mut owner, "spare", client, false).await;
    if client == AccountClient::Codex {
        target.catalogue(&[model]);
    }
    check(&mut owner, &target).await;
    target.reading(&core, 20, now() + FIVE_HOURS);
    if matches!(change, BeforeHandoverSpawn::CodexStaleLimits) {
        core.db()
            .execute(
                "UPDATE accounts SET limit_ceiling_percent = 80 WHERE id = ?1",
                [&target.id],
            )
            .unwrap();
    }
    plan(&core, &team.project, &[(&target, None)], &[], false);
    let terminal = &team.started["terminal"];
    let service = core.service();
    let store = service.store_handle().unwrap();
    let gate = service
        .pty
        .park_handover_pack_of(terminal["id"].as_str().unwrap());
    let wait_for_pack = gate.clone();
    let op = Uuid::now_v7();
    let replacement = json!({
        "role_id":team.started["role"]["id"],"expect_generation":1,"grace_ms":0,
        "by_plan":true,"client":client,"model":model,"session":"new",
        "effort":(client == AccountClient::Codex).then_some("high"),
        "expect_account_id":target.id,"handover":{"note":"skip","confirm":false}
    });
    let (reply, (parked, admitted, before, write)) = tokio::join!(
        owner.mutation("agent.relaunch", replacement, op),
        async {
            let parked = tokio::task::spawn_blocking(move || wait_for_pack.parks_within(BOUND))
                .await
                .unwrap();
            let admitted = store
                .lock()
                .unwrap()
                .pick_decision_for_op(op)
                .unwrap()
                .is_some()
                && core.machine.identity_of(team.launch.pid).is_none();
            let before = limits.load(Ordering::Acquire);
            let write = if parked {
                match change {
                    BeforeHandoverSpawn::ClaudeKey => fs::write(
                        target.home.join("settings.json"),
                        r#"{"apiKeyHelper":"fixture-only"}"#,
                    ).map_err(|error| error.to_string()),
                    BeforeHandoverSpawn::CodexProvider => fs::write(
                        target.home.join("config.toml"),
                        "model_catalog_json = 'fixture-models.json'\nmodel_provider = 'fixture'\n[model_providers.fixture]\nname = 'Fixture'\nbase_url = 'https://fixture.invalid/v1'\nenv_key = 'FIXTURE_KEY'\n",
                    ).map_err(|error| error.to_string()),
                    BeforeHandoverSpawn::CodexPin => Ok(()),
                    BeforeHandoverSpawn::CodexStaleLimits => core.db().execute(
                        "DELETE FROM account_readings WHERE account_id = ?1",
                        [&target.id],
                    ).map(drop).map_err(|error| error.to_string()),
                }
            } else {
                Ok(())
            };
            gate.open();
            (parked, admitted, before, write)
        }
    );

    assert!(
        parked && admitted,
        "the plan must be admitted before the account changes: {reply}"
    );
    write.unwrap();
    if matches!(
        change,
        BeforeHandoverSpawn::CodexStaleLimits | BeforeHandoverSpawn::CodexPin
    ) {
        if matches!(change, BeforeHandoverSpawn::CodexStaleLimits) {
            assert!(
                limits.load(Ordering::Acquire) > before,
                "the launcher proof hid the new limits question: {reply}"
            );
        }
        assert_account(ok(&reply), &target);
        let launch = codex.recv_timeout(BOUND).unwrap();
        assert_eq!(
            launch.env.get(OsStr::new("CODEX_HOME")),
            Some(target.home.as_os_str())
        );
        if matches!(change, BeforeHandoverSpawn::CodexPin) {
            assert!(
                launch
                    .args
                    .windows(2)
                    .any(|pair| pair == ["-c", r#"model_provider="openai""#]),
                "the Codex handover did not pin the built-in provider: {:?}",
                launch.args
            );
        }
    } else {
        assert_eq!(
            reply["error"]["details"]["reason"], "billing_unverified",
            "the launched plan must refuse the billing change: {reply}"
        );
        assert!(codex.try_recv().is_err());
        assert_no_launch(&core);
        assert!(terminal_generation(&core, terminal, 2).is_none());
    }
}

async fn stop_during_handover_question(stop_source: Option<bool>) {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    pack_git(&core, true);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let claude = Account::register(
        &core,
        &mut owner,
        "claude",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    claude.reading(&core, 20, now() + FIVE_HOURS);
    let (source, source_launch) = core
        .launch(&mut owner, &project, &claude.id, "worker", "worker")
        .await;
    let mut peer = verified_claude(&core, &source["terminal"], &source_launch, false).await;
    idle(&core, &mut peer, &source["terminal"], &source_launch).await;
    let (other, other_launch) = core
        .launch(&mut owner, &project, &claude.id, "other", "worker")
        .await;
    let codex = Account::register(&core, &mut owner, "codex", AccountClient::Codex, false).await;
    codex.reading(&core, 20, now() + FIVE_HOURS);
    fs::write(codex.home.join("config.toml"), "").unwrap();
    core.db()
        .execute(
            "UPDATE accounts SET sign_in = json_set(sign_in, '$.state', 'signed_in', \
             '$.method', 'chatgpt') WHERE id = ?1",
            [&codex.id],
        )
        .unwrap();
    fs::write(
        codex.home.join("models_cache.json"),
        json!({
            "client_version":"0.177.0","identity":"handover-fixture","fetched_at":timestamp(now()),
            "models":[{"slug":"gpt-6.2-sol","visibility":"list",
                "supported_reasoning_levels":[{"effort":"high"}]}]
        })
        .to_string(),
    )
    .unwrap();
    plan(
        &core,
        &project,
        &[(&claude, None), (&codex, None)],
        &[],
        false,
    );

    let (asked, question) = tokio::sync::oneshot::channel();
    let (release, held) = mpsc::channel();
    let first_version_read = Mutex::new(Some((asked, held)));
    let (launched, launches) = mpsc::channel();
    let program = core.root.path().join("bin/codex");
    fs::write(&program, "fixture Codex executable").unwrap();
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                let first = first_version_read.lock().unwrap().take();
                if let Some((asked, held)) = first {
                    let _ = asked.send(ctx.pid());
                    if held.recv_timeout(BOUND).is_err() {
                        return;
                    }
                }
                let _ = ctx.write_out(b"codex-cli 0.177.0\n");
            } else if args.last().is_some_and(|last| last == "app-server") {
                let mut buffer = Vec::new();
                while let Some(request) = protocol_line(&ctx, &mut buffer) {
                    let result = match request["method"].as_str() {
                        Some("initialize") => json!({"userAgent":"fixture"}),
                        Some("account/read") => codex_account(&ctx),
                        Some("account/rateLimits/read") => json!({"rateLimits":{"limitId":"codex","primary":{
                            "usedPercent":20,"windowDurationMins":300,"resetsAt":now()/1000+3600,
                        }}}),
                        Some("config/read") => json!({"config":{}}),
                        _ => continue,
                    };
                    if ctx.write_out(format!("{}\n", json!({"id":request["id"],"result":result})).as_bytes()).is_err() {
                        return;
                    }
                }
            } else {
                let _ = launched.send(ctx.pid());
                while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                    ctx.next_event(true, BOUND)
                {}
            }
        }),
    );
    let mut stopper = core.owner().await;
    let replacement = json!({
        "role_id":source["role"]["id"],"expect_generation":1,"grace_ms":0,
        "by_plan":true,"client":"codex","model":"gpt-6.2-sol","session":"new",
        "expect_account_id":codex.id,"handover":{"note":"skip","confirm":false}
    });
    let Some(stop_source) = stop_source else {
        core.service().pty.test_handover_question_ms(1500);
        let (handover, question_pid) = tokio::join!(
            owner.mutation("agent.relaunch", replacement, Uuid::now_v7()),
            tokio::time::timeout(BOUND, question),
        );
        let _ = release.send(());
        let question_pid = question_pid
            .expect("the timeout reached the Codex version question")
            .unwrap();
        assert_ne!(question_pid, source_launch.pid);
        let error = &handover["error"];
        assert_eq!(error["code"], "timeout", "{handover}");
        assert_eq!(error["retryable"], true, "{handover}");
        assert_eq!(error["details"]["client"], "codex", "{handover}");
        assert_eq!(
            error["message"],
            "Codex is not responding, so the replacement was not started. The agent keeps working. Try again."
        );
        assert!(core.machine.identity_of(source_launch.pid).is_some());
        let service = core.service();
        let store = service.store_handle().unwrap();
        let role = source["role"]["id"].as_str().unwrap();
        assert!(
            store
                .lock()
                .unwrap()
                .latest_handover(role)
                .unwrap()
                .is_none()
        );
        assert!(launches.try_recv().is_err());
        assert!(terminal_generation(&core, &source["terminal"], 2).is_none());
        return;
    };
    let (target, pid) = if stop_source {
        (&source, source_launch.pid)
    } else {
        (&other, other_launch.pid)
    };
    let mut args = stop(target);
    if !stop_source {
        args["stop_now"] = json!(true);
    }
    let handover_started = Instant::now();
    let (handover, (stopped, stopped_before_answer, vendor_was_waiting)) = tokio::join!(
        owner.mutation("agent.relaunch", replacement, Uuid::now_v7()),
        async {
            let question_pid = tokio::time::timeout(BOUND, question)
                .await
                .expect("the handover did not ask Codex for its version")
                .unwrap();
            assert!(core.machine.identity_of(question_pid).is_some());
            assert!(core.machine.identity_of(pid).is_some());
            let before_stop = Instant::now();
            let mut stopping = std::pin::pin!(stopper.mutation("agent.stop", args, Uuid::now_v7()));
            // Codex's ten-second version budget reserves two seconds for process cleanup.
            let early = tokio::time::timeout(Duration::from_millis(3500), &mut stopping).await;
            let stopped_before_answer = early.as_ref().is_ok_and(|reply| reply["ok"] == true)
                && core.machine.identity_of(pid).is_none();
            let vendor_was_waiting = core.machine.identity_of(question_pid).is_some();
            let _ = release.send(());
            let stopped = match early {
                Ok(reply) => reply,
                Err(_) => stopping.await,
            };
            println!(
                "Handover version read reached in {} ms. Stop replied in {} ms. Before vendor answer: {stopped_before_answer}.",
                before_stop.duration_since(handover_started).as_millis(),
                before_stop.elapsed().as_millis(),
            );
            (stopped, stopped_before_answer, vendor_was_waiting)
        }
    );

    assert!(vendor_was_waiting, "Codex left before its release");
    let role = source["role"]["id"].as_str().unwrap();
    if stop_source {
        let service = core.service();
        let store = service.store_handle().unwrap();
        let admission = store.lock().unwrap().latest_handover(role).unwrap();
        assert!(
            admission.is_none(),
            "the handover was admitted after Stop was requested during the question: {handover}"
        );
        assert!(
            stopped_before_answer,
            "the outgoing agent did not stop: {stopped}"
        );
        assert_eq!(handover["ok"], false, "{handover}");
        assert_eq!(handover["error"]["code"], "interrupted", "{handover}");
        assert!(
            launches.try_recv().is_err(),
            "the handover launched a successor"
        );
        assert!(terminal_generation(&core, &source["terminal"], 2).is_none());
    } else {
        assert!(
            stopped_before_answer,
            "Stop now of another agent did not finish while Codex was silent: {stopped}"
        );
        assert_account(ok(&handover), &codex);
        launches
            .recv_timeout(BOUND)
            .expect("the handover did not launch");
    }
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
    let reply = window
        .req("terminal.list", json!({"project_id":team.project}))
        .await;
    let tab = ok(&reply)["terminals"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["id"] == terminal["id"])
        .unwrap();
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

    // Finish the pending return-stop before the queue can resume the reviewer.
    let mut args = stop(resumed);
    args["stop_now"] = json!(true);
    let stopped = owner.mutation("agent.stop", args, Uuid::now_v7()).await;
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_limit_prompt_hands_a_silent_successor_to_recovery() {
    a_codex_limit_prompt_with_a_silent_successor(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_limit_prompt_tells_the_person_when_recovery_is_off() {
    a_codex_limit_prompt_with_a_silent_successor(false).await;
}

async fn a_codex_limit_prompt_with_a_silent_successor(recover: bool) {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    core.service().pty.test_queue_turn_gates();
    let codex_runs = fake_codex(&core);
    let mut owner = core.owner().await;
    let project = core.project("team");
    pack_git(&core, true);
    let source = Account::create_codex(&mut owner, "source").await;
    source.catalogue(&["gpt-6.2-sol"]);
    crate::ipc::control::tests::account_plan::paid_sign_in::trust_hooks(&core, &source);
    source.reading(&core, 20, now() + FIVE_HOURS);
    let (antigravity, _, _) = agy(&core, &mut owner).await;
    let _vendor = Vendor::install(&core);
    check(&mut owner, &antigravity).await;
    antigravity_first(&core);
    plan(
        &core,
        &project,
        &[(&source, None), (&antigravity, None)],
        &[],
        true,
    );
    let started = start_codex(&mut owner, &project, &source, "worker").await;
    let terminal = &started["terminal"];
    let terminal_id = terminal["id"].as_str().unwrap();
    let role_id = started["role"]["id"].as_str().unwrap();
    let launch = codex_runs.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&source, &launch);
    prove_codex(&core, terminal, &launch, false).await;
    codex_notify(&mut owner, terminal, &launch.session).await;
    ok(&owner
        .req(
            "role.recovery.set",
            json!({
                "role_id":role_id, "on_reboot":false, "on_crash":false, "on_reset":recover,
                "authority":"ade", "expect_revision":0,
            }),
        )
        .await);

    let questions = hold_handover_antigravity_version(&core);
    let service = core.service();
    service.pty.test_handover_question_ms(1500);
    service.notifications.test_capture(&service);
    let rollout = source.home.join(format!(
        "sessions/2026/12/18/rollout-2026-12-18T00-00-00-{}.jsonl",
        launch.session
    ));
    let mut conversation = fs::read_to_string(&rollout).unwrap();
    for (role, kind, words) in [
        ("user", "input_text", "Check the project build"),
        ("assistant", "output_text", "The build passes."),
    ] {
        let row = json!({"type":"response_item","timestamp":timestamp(now()),
            "payload":{"type":"message","role":role,"content":[{"type":kind,"text":words}]}});
        conversation.push_str(&format!("{row}\n"));
    }
    let stopped_at_limit = json!({
        "type":"event_msg","timestamp":timestamp(now()),
        "payload":{"type":"task_complete","error":{"codex_error_info":"usage_limit_exceeded"}},
    });
    conversation.push_str(&format!("{stopped_at_limit}\n"));
    source.reading(&core, 100, now() + FIVE_HOURS);
    fs::write(rollout, conversation).unwrap();
    wait("Antigravity was asked from the limit prompt", || {
        (questions.load(Ordering::Acquire) > 0).then_some(())
    })
    .await;
    let shared = service.store_handle().unwrap();
    let episode = || shared.lock().unwrap().episode_of(role_id, 1).unwrap();
    if recover {
        use std::io::Write as _;

        let watching = Instant::now();
        wait(
            "the limit prompt stops after the only successor stays silent",
            || {
                terminal_generation(&core, terminal, 1)
                    .is_none()
                    .then_some(())
            },
        )
        .await;
        writeln!(
            std::io::stderr().lock(),
            "Codex silent successor: stopped generation observed at {} ms",
            watching.elapsed().as_millis()
        )
        .unwrap();
        // The stopped row can be visible before the core asks recovery to look again.
        let waiting = wait("the stopped agent was handed to recovery", || {
            crate::supervisor::duty::tick(&service);
            episode()
        })
        .await;
        writeln!(
            std::io::stderr().lock(),
            "Codex silent successor: recovery episode observed at {} ms",
            watching.elapsed().as_millis()
        )
        .unwrap();
        assert_eq!(
            waiting.wait_reason.as_deref(),
            Some("handover_unanswered_antigravity")
        );
        assert_eq!(waiting.attempts, 0);
        assert_eq!(
            waiting.due_at,
            waiting.wait_started_at.map(|at| at + 60_000)
        );
        assert!(service.notifications.test_desktop_notices().is_empty());
    } else {
        wait(
            "the person was told the agent stopped without a successor",
            || {
                core.trace
                    .0
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|event| {
                        event.stage == Stage::Core("notifications.gate_stop")
                            && event.tag == terminal_id
                    })
                    .then_some(())
            },
        )
        .await;
        wait("the desktop received the no-account notice", || {
            service
                .notifications
                .test_desktop_notices()
                .into_iter()
                .find(|notice| {
                    notice.text.starts_with(
                        "Stopped at the account limit: the project plan has no account to move to.",
                    )
                })
        })
        .await;
        let features = [FEATURES, &["limit_goes_on"]].concat();
        let (mut window, _) = core.hello(core.owner_pid, None, &features).await;
        let tabs = window
            .req("terminal.list", json!({"project_id":project}))
            .await;
        let tab = ok(&tabs)["terminals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tab| tab["id"] == terminal_id)
            .unwrap();
        assert_eq!(tab["limit_goes_on"], false, "{tab}");
        assert_eq!(tab["agent"]["gate_stop"]["gate"], "vendor_limit", "{tab}");
        assert!(episode().is_none());
    }
    assert!(terminal_generation(&core, terminal, 2).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_claude_folder_wait_uses_the_remaining_handover_budget() {
    use crate::accounts::handover_deadline;

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let account =
        Account::register(&core, &mut owner, "held", AccountClient::ClaudeCode, false).await;
    let service = core.service();
    let row = service
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .account(&account.id)
        .unwrap()
        .unwrap();
    let held = service.accounts.folders.test_hold(row.canonical.as_path());
    let (send, result) = mpsc::channel();
    let probe = thread::spawn(move || {
        let answer = handover_deadline::check(Instant::now() + Duration::from_millis(500), || {
            service.test_holds_claude(&row)
        });
        let _ = send.send(answer);
    });
    let while_held = result.recv_timeout(Duration::from_secs(4));
    drop(held);
    probe.join().unwrap();
    assert_eq!(
        while_held,
        Ok(Err(AccountClient::ClaudeCode)),
        "the handover kept waiting for the held folder beyond its budget"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_introduction_uses_the_same_budget_as_the_previous_handover_question() {
    use crate::accounts::handover_deadline;

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let home = core.root.path().join("introduced");
    let settings = home.join("settings.json");
    fs::create_dir_all(&home).unwrap();
    // Registration must settle by settings so it does not leave an introduction running.
    fs::write(&settings, r#"{"apiKeyHelper":"fixture"}"#).unwrap();
    let account = Account::register(
        &core,
        &mut owner,
        "introduced",
        AccountClient::ClaudeCode,
        false,
    )
    .await;
    let service = core.service();
    let row = wait("registration settled from the fixture setting", || {
        service
            .store_handle()
            .unwrap()
            .lock()
            .unwrap()
            .account(&account.id)
            .unwrap()
            .filter(|row| row.account.sign_in.method.as_deref() == Some("api_key_helper"))
    })
    .await;
    fs::remove_file(&settings).unwrap();

    let (asked, question) = mpsc::channel();
    let (release, released) = mpsc::channel();
    let released = Mutex::new(released);
    core.machine.register_program(
        core.root.path().canonicalize().unwrap().join("bin/claude"),
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["mcp", "serve"] {
                let _ = asked.send(());
                let _ = released.lock().unwrap().recv_timeout(BOUND);
            } else if args == ["--version"] {
                let _ = ctx.write_out(b"2.1.345 (Claude Code)\n");
            }
        }),
    );
    let (send, result) = mpsc::channel();
    let probe = thread::spawn(move || {
        let start = Instant::now();
        let answer = handover_deadline::check(start + Duration::from_millis(1500), || {
            // The first question spends part of the same budget without expiring it.
            assert!(handover_deadline::remaining(AccountClient::Codex).is_some());
            thread::sleep(Duration::from_millis(400));
            service.test_claude_status(&row)
        });
        let _ = send.send(answer.err());
    });
    let reached = question.recv_timeout(BOUND);
    let while_unanswered = result.recv_timeout(Duration::from_secs(4));
    let _ = release.send(());
    probe.join().unwrap();
    reached.expect("Claude received the introduction");
    assert_eq!(
        while_unanswered,
        Ok(Some(AccountClient::ClaudeCode)),
        "Claude's introduction did not end within the remaining handover budget"
    );
}
