//! Antigravity names the end of a turn and not its start. Its stop at a limit outlives the agent.
use super::*;

const OFFER: &str = "confirm_unknown_limit";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_press_after_an_antigravity_stop_asks_also_once_the_agent_has_ended() {
    for ends in [false, true] {
        let core = Core::start_fixture(
            FakeContainment::Cgroup,
            "recovery_tick_ms = 600000\n",
            Some(SAFE_CLAUDE_MANAGED_SETTINGS),
        );
        let service = core.service();
        service.pty.test_queue_turn_gates();
        let mut owner = core.owner().await;
        let agent = Agy::start(&core, &mut owner).await;
        let home = &agent.account.home;
        let transcript = crate::agents::antigravity::transcript_path(home, &agent.session);
        fs::create_dir_all(transcript.parent().unwrap()).unwrap();
        fs::write(transcript, "").unwrap();
        agent.reports(&core, "SessionStart", json!({}));
        wait("the Antigravity session can be resumed", || {
            let stored = adapter(&core, &agent.terminal)?;
            (stored["binding"]["session"]["resumable"] == true).then_some(())
        })
        .await;
        let terms = json!({"account_id":agent.account.id, "overage":"unknown"});
        ok(&owner.req("account.update", terms).await);
        // From now on the client gives no numbers.
        let (sent, launches) = mpsc::channel();
        core.machine.register_program(
            core.root.path().join("bin/agy"),
            Arc::new(move |ctx: ProcCtx, args| {
                if args == ["--version"] {
                    ctx.write_out(b"1.5.32\n").unwrap();
                } else if args == ["usage", "--json"] {
                    ctx.exit(1);
                } else {
                    sent.send(()).unwrap();
                    while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                        ctx.next_event(true, BOUND)
                    {}
                }
            }),
        );
        let stop_at_limit = json!({"terminationReason":"ERROR",
            "error":"Error 429: RESOURCE_EXHAUSTED"});
        agent.reports(&core, "Stop", stop_at_limit);
        let stored = adapter(&core, &agent.terminal).unwrap();
        assert_eq!(stored["binding"]["state"], "at_limit", "{stored}");
        let stands = || {
            let shared = store(&core);
            let store = shared.lock().unwrap();
            let stop = store.newest_limit_stop(&agent.account.id, None, now());
            stop.unwrap()
        };
        let stop = stands().expect("Antigravity stands at its limit");
        let mut args = json!({"role_id":stored["binding"]["role_id"],
            "expect_generation":agent.terminal["generation"], "grace_ms":0});
        if ends {
            ok(&owner
                .mutation("agent.stop", args.clone(), Uuid::now_v7())
                .await);
            stopped(&core, &agent.terminal).await;
            let still = stands().is_some_and(|now| now.same_as(stop));
            assert!(still, "the stop went with its agent");
        }
        args["session"] = json!("resume");
        let asked = owner
            .mutation("agent.relaunch", args.clone(), Uuid::now_v7())
            .await;
        println!("ADE1105 Antigravity, ended {ends}: {asked}");
        assert_eq!(asked["ok"], false, "started without a question: {asked}");
        assert!(launches.try_recv().is_err(), "started without a question");
        let offer = &asked["error"]["details"][OFFER];
        assert_eq!(offer["may_charge_extra"], true, "{asked}");
        args[OFFER] = json!({"offer_id":offer["offer_id"], "confirm_extra_charge":true});
        args["expect_account_id"] = json!(agent.account.id);
        let started = owner.mutation("agent.relaunch", args, Uuid::now_v7()).await;
        println!("ADE1105 Antigravity after the yes, ended {ends}: {started}");
        assert_eq!(started["ok"], true, "a fair yes was refused: {started}");
        launches.recv_timeout(BOUND).unwrap();
        assert!(launches.try_recv().is_err(), "one yes starts once");
    }
}
