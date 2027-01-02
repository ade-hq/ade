use super::*;

struct HeldRead {
    entered: mpsc::Receiver<()>,
    answer: mpsc::Sender<()>,
    launches: mpsc::Receiver<u32>,
}

impl HeldRead {
    fn install(core: &Core) -> Self {
        let (entered, received) = mpsc::channel();
        let (answer, release) = mpsc::channel();
        let release = std::sync::Mutex::new(release);
        let (sent, launches) = mpsc::channel();
        let reads = Arc::new(AtomicUsize::new(0));
        let usage = reads.clone();
        core.machine.register_program(
            core.root.path().join("bin/agy"),
            Arc::new(move |ctx: ProcCtx, args| {
                if args == ["--version"] {
                    ctx.write_out(b"1.5.32\n").unwrap();
                } else if args == ["usage", "--json"] {
                    if usage.fetch_add(1, Ordering::AcqRel) == 0 {
                        entered.send(()).unwrap();
                        release.lock().unwrap().recv_timeout(BOUND).unwrap();
                    }
                    ctx.write_out(&agy_usage()).unwrap();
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
        Self {
            entered: received,
            answer,
            launches,
        }
    }
}

struct Team {
    core: Core,
    owner: Client,
    project: String,
    account: Account,
    lead: Launch,
}

impl Team {
    async fn new() -> Self {
        let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
        let mut owner = core.owner().await;
        let project = core.project("team");
        let claude =
            Account::register(&core, &mut owner, "lead", AccountClient::ClaudeCode, false).await;
        claude.reading(&core, 20, now() + FIVE_HOURS);
        let (_, lead) = core
            .launch(&mut owner, &project, &claude.id, "pm", "pm")
            .await;
        let (account, _, _) = agy(&core, &mut owner).await;
        Self {
            core,
            owner,
            project,
            account,
            lead,
        }
    }

    fn named(&self) -> Value {
        json!({
            "project_id":self.project,"role":{"key":"worker","title":"worker"},
            "client":"antigravity","account_id":self.account.id,"model":MODEL,
            "cwd":{"kind":"project"},"control":{"set":"worker"}
        })
    }

    async fn running(&mut self) -> Value {
        let args = self.named();
        let vendor = Vendor::install(&self.core);
        let first = self
            .owner
            .mutation("agent.start", args, Uuid::now_v7())
            .await;
        let started = ok(&first).clone();
        vendor.launches.recv_timeout(BOUND).unwrap();
        started
    }

    async fn lead(&self) -> Client {
        self.core.capability(&self.lead).await.0
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_during_antigravity_relaunch_preflight_wins() {
    let mut team = Team::new().await;
    let started = team.running().await;
    let vendor = HeldRead::install(&team.core);
    let mut lead = team.lead().await;
    let mut args = stop(&started);
    args["session"] = json!("new");
    args["account_id"] = json!(team.account.id);
    let relaunch =
        tokio::spawn(async move { lead.mutation("agent.relaunch", args, Uuid::now_v7()).await });
    vendor.entered.recv_timeout(BOUND).unwrap();
    let mut args = stop(&started);
    args["stop_now"] = json!(true);
    ok(&team
        .owner
        .mutation("agent.stop", args, Uuid::now_v7())
        .await);
    assert!(!relaunch.is_finished());
    vendor.answer.send(()).unwrap();
    let refused = relaunch.await.unwrap();
    assert_eq!(
        refused["error"]["code"], "interrupted",
        "the person's Stop wins: {refused}"
    );
    assert_eq!(
        refused["error"]["details"]["phase"], "checking",
        "{refused}"
    );
    assert!(vendor.launches.try_recv().is_err());
    assert!(terminal_generation(&team.core, &started["terminal"], 2).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_removal_during_antigravity_start_preflight_wins() {
    let mut team = Team::new().await;
    let started = team.running().await;
    ok(&team
        .owner
        .mutation("agent.stop", stop(&started), Uuid::now_v7())
        .await);
    let vendor = HeldRead::install(&team.core);
    let mut lead = team.lead().await;
    let args = team.named();
    let start =
        tokio::spawn(async move { lead.mutation("agent.start", args, Uuid::now_v7()).await });
    vendor.entered.recv_timeout(BOUND).unwrap();
    let id = &started["role"]["id"];
    ok(&team
        .owner
        .mutation("role.remove", json!({"role_id":id}), Uuid::now_v7())
        .await);
    assert!(!start.is_finished());
    vendor.answer.send(()).unwrap();
    let refused = start.await.unwrap();
    assert_eq!(
        refused["error"]["code"], "not_found",
        "the person's Removal wins: {refused}"
    );
    assert_eq!(refused["error"]["details"]["id"], *id, "{refused}");
    assert!(vendor.launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_antigravity_starts_take_the_same_role_turn_before_preflight() {
    let team = Team::new().await;
    let vendor = HeldRead::install(&team.core);
    let mut first = team.lead().await;
    let mut second = team.lead().await;
    let args = team.named();
    let first_args = args.clone();
    let first = tokio::spawn(async move {
        first
            .mutation("agent.start", first_args, Uuid::now_v7())
            .await
    });
    vendor.entered.recv_timeout(BOUND).unwrap();
    second.id += 1;
    second
        .send(&json!({
            "t":"req","id":second.id,"op":"agent.start","op_id":Uuid::now_v7(),"args":args
        }))
        .await;
    let serialized = team
        .core
        .service()
        .pty
        .test_role_turn_is_held(&team.project, "worker");
    vendor.answer.send(()).unwrap();
    let first = first.await.unwrap();
    let second = second.read().await;
    assert!(
        serialized,
        "the first start must own the role while it asks: {first} / {second}"
    );
    assert_account(ok(&first), &team.account);
    assert_eq!(second["error"]["code"], "role_running", "{second}");
    vendor.launches.recv_timeout(BOUND).unwrap();
    assert!(vendor.launches.try_recv().is_err());
}
