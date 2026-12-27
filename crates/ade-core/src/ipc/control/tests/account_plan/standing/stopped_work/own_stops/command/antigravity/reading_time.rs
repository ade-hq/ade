use super::*;
use crate::ipc::control::tests::account_plan::reading_questions::check_saved_question;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_antigravity_answer_keeps_the_time_of_its_question() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let service = core.service();
    service.pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let agent = Agy::start(&core, &mut owner).await;
    let (asked, awaiting) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let held = Mutex::new(held);
    core.machine.register_program(
        core.root.path().join("bin/agy"),
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"1.5.32\n").unwrap();
            } else if args == ["usage", "--json"] {
                asked.send(()).unwrap();
                held.lock().unwrap().recv_timeout(BOUND).unwrap();
                ctx.write_out(&usage()).unwrap();
            }
        }),
    );
    let id = agent.account.id.clone();
    let before = now();
    let read = std::thread::spawn(move || service.check_sign_in(&id, None).unwrap());
    awaiting.recv_timeout(BOUND).unwrap();
    let reached = now();
    wait("Antigravity's question predates the stop", || {
        (now() > reached).then_some(())
    })
    .await;
    agent.reports(
        &core,
        "Stop",
        json!({"terminationReason":"ERROR","error":"Error 429: RESOURCE_EXHAUSTED"}),
    );
    assert_eq!(
        adapter(&core, &agent.terminal).unwrap()["binding"]["state"],
        "at_limit"
    );
    let cut = now();
    release.send(()).unwrap();
    read.join().unwrap();
    check_saved_question(&core, &agent.account, before, cut);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_full_antigravity_usage_answer_requires_a_persons_confirmation() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let mut owner = core.owner().await;
    let agent = Agy::start(&core, &mut owner).await;
    let (sent, launched) = mpsc::channel();
    core.machine.register_program(
        core.root.path().join("bin/agy"),
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"1.5.32\n").unwrap();
            } else if args == ["usage", "--json"] {
                let mut full: Value = serde_json::from_slice(&usage()).unwrap();
                for group in full["command"]["data"]["groups"].as_array_mut().unwrap() {
                    for bucket in group["buckets"].as_array_mut().unwrap() {
                        bucket["remaining_fraction"] = json!(0);
                    }
                }
                ctx.write_out(full.to_string().as_bytes()).unwrap();
            } else {
                sent.send(()).unwrap();
                while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                    ctx.next_event(true, BOUND)
                {}
            }
        }),
    );
    let reading = owner
        .req(
            "account.check_sign_in",
            json!({"account_id":agent.account.id}),
        )
        .await;
    let limits = &ok(&reading)["account"]["limits"];
    assert_eq!(limits["verdict"], "full", "{reading}");
    let mut args = json!({
        "project_id":agent.project, "role":{"key":"next","title":"Next"},
        "client":"antigravity", "account_id":agent.account.id,
        "cwd":{"kind":"project"}, "control":{"set":"worker"},
    });
    let refused = owner
        .mutation("agent.start", args.clone(), Uuid::now_v7())
        .await;
    assert_eq!(
        refused["error"]["details"]["confirm_full_limit"]["read_at"], limits["read_at"],
        "the stored Antigravity answer must offer confirmation: {refused}"
    );
    assert!(matches!(
        launched.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    assert!(terminal_generation(&core, &agent.terminal, 1).is_some());

    args["confirm_full_limit"] = json!({"read_at":limits["read_at"]});
    let confirmed = owner.mutation("agent.start", args, Uuid::now_v7()).await;
    assert_account(ok(&confirmed), &agent.account);
    launched.recv_timeout(BOUND).unwrap();
}
