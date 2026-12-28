use super::super::by_agents::the_lead_sends_on;
use super::*;

#[derive(Clone, Copy, Debug, PartialEq)]
enum AfterStop {
    Silent,
    UnknownTopUp,
    Expired,
    ChangedSignIn,
    Possible,
    NewCredits,
    Full,
}

pub(super) fn assert_no_room_after_the_question(core: &Core, account: &Account) {
    let handle = core.service().store_handle().unwrap();
    let row = handle
        .lock()
        .unwrap()
        .account(&account.id)
        .unwrap()
        .unwrap();
    let reading = row.account.limits.expect("the later question was recorded");
    assert!(reading.windows.is_empty());
    assert!(reading.codex_credits.is_none());
}

async fn starts_after(what: AfterStop) {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 30000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    core.service().pty.test_queue_turn_gates();
    let hold = Arc::new(AtomicBool::new(false));
    let waiting = Arc::new(AtomicBool::new(false));
    let launches = fake_codex_with_requests(&core, {
        let (hold, waiting) = (hold.clone(), waiting.clone());
        move |ctx, method| {
            if method != "account/rateLimits/read" || !hold.load(Ordering::Acquire) {
                return;
            }
            waiting.store(true, Ordering::Release);
            while hold.load(Ordering::Acquire)
                && matches!(
                    ctx.next_event(true, Duration::from_millis(10)),
                    Ok(Event::Tick | Event::Resize(_) | Event::Input(_))
                )
            {}
        }
    });
    let mut team = Team::start(&core).await;
    let (account, stopped, first) = team.codex(&core, &launches).await;
    let project = team.project.clone();
    let source = start_codex(&mut team.owner, &project, &account, "source").await;
    let started = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&account, &started);
    prove_codex(&core, &source["terminal"], &started, false).await;
    can_go_on(&core, &source).await;
    let (source, original) = team.resume(&source, &launches).await;
    write_codex_rollout(&account, &original);
    prove_codex(&core, &source["terminal"], &original, true).await;
    can_go_on(&core, &source).await;

    let money = if what == AfterStop::UnknownTopUp {
        Money::TopUpUnknown
    } else {
        Money::Off
    };
    credits(&core, &mut team.owner, &account, money).await;
    if what == AfterStop::Expired {
        let expired = now() - core.service().accounts.limits.fresh_ms - 1;
        under_lock(&core, || {
            assert_eq!(core.db().execute(
                "UPDATE accounts SET extra_charge_evidence = json_set(extra_charge_evidence, '$.program.at', ?2)
                 WHERE id = ?1",
                params![account.id, expired],
            ).unwrap(), 1);
        });
    }
    codex_reaches_limit(&core, &account, &stopped, &first).await;
    after(now()).await;

    let silence = account.home.join(TELLS_NO_LIMITS);
    fs::write(&silence, "").unwrap();
    let before = starts(&core, 0).len();
    let mut owner = core.owner().await;
    hold.store(true, Ordering::Release);
    let (answer, ()) = tokio::join!(the_lead_sends_on(&core, &team, &source), async {
        wait("the Codex question after the stop", || {
            waiting.load(Ordering::Acquire).then_some(())
        })
        .await;
        match what {
            AfterStop::ChangedSignIn => {
                // Replace the synthetic sign-in file while the original question remains open.
                fs::write(account.home.join("auth.json"), r#"{"fixture":2}"#).unwrap();
            }
            AfterStop::Possible => {
                ok(&owner
                    .req(
                        "account.update",
                        json!({
                            "account_id":account.id, "overage":"possible",
                        }),
                    )
                    .await);
            }
            AfterStop::NewCredits | AfterStop::Full => {
                let mut reply = json!({"rateLimits":{"limitId":"codex", "credits":{
                    "hasCredits":true,"balance":"1","unlimited":false,
                }}});
                if what == AfterStop::Full {
                    reply["rateLimits"]["credits"] =
                        json!({"hasCredits":false,"balance":"0","unlimited":false});
                    reply["rateLimits"]["primary"] = json!({"usedPercent":100,"windowDurationMins":300,"resetsAt":now()/1000+3600});
                }
                fs::write(account.home.join(CODEX_LIMIT_ANSWER), reply.to_string()).unwrap();
                fs::remove_file(&silence).unwrap();
            }
            AfterStop::Silent | AfterStop::UnknownTopUp | AfterStop::Expired => {}
        }
        hold.store(false, Ordering::Release);
    });
    if what == AfterStop::Silent {
        began_once(&core, before, &answer);
        let launched = launches.recv_timeout(BOUND).unwrap();
        assert_eq!(launched.session, original.session);
        assert_eq!(
            launched.env.get(OsStr::new("CODEX_HOME")),
            Some(account.home.as_os_str())
        );
        assert_no_room_after_the_question(&core, &account);
    } else {
        let reason = if what == AfterStop::Full {
            "vendor_limit_reached"
        } else {
            "vendor_limit_unknown"
        };
        assert_eq!(answer["ok"], false, "{what:?}: {answer}");
        assert_eq!(
            answer["error"]["details"]["reason"], reason,
            "{what:?}: {answer}"
        );
        began_nothing(&core, before, &answer);
        super::super::by_agents::still_runs(&core, &source, &answer);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_can_continue_on_codex_with_confirmed_zero_and_top_up_off() {
    starts_after(AfterStop::Silent).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_cannot_continue_on_codex_by_an_unusable_charge_answer() {
    for what in [
        AfterStop::UnknownTopUp,
        AfterStop::Expired,
        AfterStop::ChangedSignIn,
        AfterStop::Possible,
        AfterStop::NewCredits,
        AfterStop::Full,
    ] {
        starts_after(what).await;
    }
}
