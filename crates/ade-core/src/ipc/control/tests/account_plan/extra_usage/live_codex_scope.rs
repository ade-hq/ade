use super::super::{holds::store, paid_sign_in::trust_hooks};
use super::*;
use crate::{
    accounts::{
        gate::{Gates, StartLimitCheck},
        moves::{BillingCheck, TargetRequest, no_answer},
    },
    wire::common::{Error, ErrorCode},
};

const FIRST: ChatGpt = ChatGpt {
    email: Some("first@example.invalid"),
    plan: "plus",
};
const SECOND: ChatGpt = ChatGpt {
    email: Some("second@example.invalid"),
    ..FIRST
};
const UNNAMED: ChatGpt = ChatGpt {
    email: None,
    ..FIRST
};
const PRO: ChatGpt = ChatGpt {
    plan: "pro",
    ..UNNAMED
};

#[derive(Clone, Copy, Debug)]
struct ChatGpt {
    email: Option<&'static str>,
    plan: &'static str,
}

#[derive(Clone, Copy, Debug)]
enum Status {
    ChatGpt(ChatGpt),
    Key,
    SignedOut,
    OtherProvider,
    Silent,
}

#[derive(Clone, Copy, Debug)]
enum Road {
    Move,
    MoveByCore,
    Payer,
}

#[derive(Clone, Copy, Debug)]
enum HeldQuota {
    BeforeBreak,
    WhileBroken,
    AcrossBreakAndHeal,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_held_quota_cannot_write_across_a_payer_scope_break() {
    let mut failures = Vec::new();
    for order in [
        HeldQuota::BeforeBreak,
        HeldQuota::WhileBroken,
        HeldQuota::AcrossBreakAndHeal,
    ] {
        failures.extend(held_quota_during_scope_change(order).await);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

async fn held_quota_during_scope_change(order: HeldQuota) -> Option<String> {
    let core = core();
    let service = core.service();
    service.pty.test_park_periodic_gate_checks();
    service.pty.test_queue_turn_gates();
    type QuotaPause = (tokio::sync::oneshot::Sender<()>, mpsc::Receiver<()>);
    let pause = Arc::new(Mutex::new(None::<QuotaPause>));
    let parked_reply = Arc::clone(&pause);
    let reads = Arc::new(AtomicUsize::new(0));
    let asked = Arc::clone(&reads);
    let launches = fake_codex_with_limit_reply(
        &core,
        "0.177.0",
        move |_, method| {
            if method == "account/rateLimits/read" {
                asked.fetch_add(1, Ordering::SeqCst);
                let paused = parked_reply.lock().unwrap().take();
                if let Some((arrived, resume)) = paused {
                    arrived.send(()).unwrap();
                    resume
                        .recv_timeout(BOUND)
                        .expect("release the held quota reply");
                }
            }
        },
        |_, _| {},
        || {
            json!({"rateLimits":{
                "limitId":"codex",
                "primary":{"usedPercent":41,"windowDurationMins":300,"resetsAt":now()/1000+3600},
                "credits":{"hasCredits":true,"unlimited":false,"balance":"5"},
            }})
        },
    );
    let mut owner = core.owner().await;
    let mut reader = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "held").await;
    let id = &account.id;
    let status = owner
        .req("account.check_sign_in", json!({"account_id":id}))
        .await;
    assert_eq!(ok(&status)["account"]["sign_in"]["plan"], "plus");
    let answer = owner
        .req("account.update", json!({"account_id":id,"overage":"none"}))
        .await;
    assert_eq!(ok(&answer)["account"]["overage"], "none");
    account.reading_at(&core, 100, now() + HOUR_MS, now() - 1_000);
    let saved = || store(&core).lock().unwrap().account(id).unwrap().unwrap();
    let original = saved();
    let sign_in = &original.account.sign_in;
    assert!(original.account.limits.is_some());
    let signed_in_with = account.home.join(SIGNED_IN_WITH);
    let break_scope = || async {
        fs::write(&signed_in_with, NOBODY).unwrap();
        let refusal = check(&core, Road::Payer, &project, &account, &account)
            .await
            .unwrap_err();
        assert_eq!(refusal.details["skipped"]["reason"], "signed_out");
        let broken = saved();
        assert!(broken.charges.codex_scope_broken());
        assert_eq!(&broken.account.sign_in, sign_in);
    };
    if matches!(order, HeldQuota::WhileBroken) {
        break_scope().await;
    }

    let before = reads.load(Ordering::SeqCst);
    let (arrived, parked) = tokio::sync::oneshot::channel();
    let (release, resume) = mpsc::channel();
    *pause.lock().unwrap() = Some((arrived, resume));
    let change_scope = async {
        tokio::time::timeout(BOUND, parked)
            .await
            .expect("the quota request must reach the fixture")
            .unwrap();
        if !matches!(order, HeldQuota::WhileBroken) {
            break_scope().await;
        }
        if !matches!(order, HeldQuota::BeforeBreak) {
            fs::remove_file(&signed_in_with).unwrap();
            let response = owner
                .req(
                    "account.update",
                    json!({"account_id":id,"codex_top_up":"on"}),
                )
                .await;
            assert_eq!(ok(&response)["account"]["overage"], "possible");
        }
        let before_reply = saved();
        assert_eq!(&before_reply.account.sign_in, sign_in);
        assert!(before_reply.charges.evidence.program.is_none());
        assert_eq!(
            before_reply.charges.codex_scope_broken(),
            matches!(order, HeldQuota::BeforeBreak)
        );
        release.send(()).unwrap();
        before_reply
    };
    let (response, before_reply) = tokio::join!(
        reader.req("account.read_limits", json!({"account_id":id})),
        change_scope
    );
    assert_eq!(reads.load(Ordering::SeqCst) - before, 1);
    let after = saved();
    if after.account.limits != before_reply.account.limits
        || after.charges.evidence.program != before_reply.charges.evidence.program
    {
        return Some(format!(
            "a held quota reply must not write a reading or charge evidence across the payer break ({order:?}): {response}"
        ));
    }
    assert!(after.account.limits.is_none());
    assert!(after.charges.evidence.program.is_none());
    assert_eq!(&after.account.sign_in, sign_in);
    assert!(launches.try_recv().is_err());
    None
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_quota_probe_keeps_its_interval_until_the_payer_scope_heals() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_tick_ms = 600000\nreading_min_interval_ms = 600000\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    );
    let service = core.service();
    service.pty.test_park_periodic_gate_checks();
    service.pty.test_queue_turn_gates();
    let vendor = fake_vendor(&core, FIRST);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "signed-out").await;
    let id = &account.id;
    let args = json!({"account_id":id});
    ok(&owner.req("account.check_sign_in", args.clone()).await);
    ok(&owner
        .req("account.update", json!({"account_id":id,"overage":"none"}))
        .await);
    let saved = || store(&core).lock().unwrap().account(id).unwrap().unwrap();
    let read_count = || vendor.limit_reads.load(Ordering::SeqCst);

    *vendor.status.lock().unwrap() = Status::SignedOut;
    let refused = check(&core, Road::Payer, &project, &account, &account)
        .await
        .unwrap_err();
    assert_eq!(refused.details["skipped"]["reason"], "signed_out");
    assert!(saved().charges.codex_scope_broken());

    let before = read_count();
    for _ in 0..2 {
        let response = owner.req("account.read_limits", args.clone()).await;
        assert!(ok(&response)["reading"].is_null(), "{response}");
    }
    assert_eq!(
        read_count() - before,
        1,
        "two reads while the payer scope is broken must ask Codex once"
    );
    let reading = tokio::task::block_in_place(|| service.read_limits_after_stop(id, now()));
    assert!(reading.unwrap().reading.is_none());
    assert_eq!(read_count() - before, 1, "a stop read keeps the interval");
    let broken = saved();
    assert!(broken.account.limits.is_none());
    assert!(broken.limit_failure.is_none());
    assert!(broken.charges.evidence.program.is_none());

    *vendor.status.lock().unwrap() = Status::ChatGpt(FIRST);
    ok(&owner.req("account.check_sign_in", args).await);
    assert!(!saved().charges.codex_scope_broken());
    let asked = tokio::task::block_in_place(|| {
        service.check_start_gates_with_read(
            id,
            Some(&project),
            Gates::Pressed,
            StartLimitCheck {
                refresh_for: Some(id),
                ..StartLimitCheck::default()
            },
        )
    });
    assert!(
        asked.unwrap(),
        "a press can read as soon as the scope heals"
    );
    assert_eq!(read_count() - before, 2);
    assert!(saved().account.limits.is_some());
    assert!(vendor.launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_move_retires_no_extra_charges_for_another_chatgpt_account() {
    changed_sign_in(Road::Move, FIRST, Status::ChatGpt(SECOND)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_payer_retires_no_extra_charges_for_another_chatgpt_account() {
    changed_sign_in(Road::Payer, FIRST, Status::ChatGpt(SECOND)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_retires_the_answer_when_the_identity_appears_or_disappears() {
    for road in [Road::Move, Road::Payer] {
        changed_sign_in(road, FIRST, Status::ChatGpt(UNNAMED)).await;
        changed_sign_in(road, UNNAMED, Status::ChatGpt(FIRST)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_retires_the_answer_when_the_plan_kind_changes() {
    for road in [Road::Move, Road::Payer] {
        changed_sign_in(road, UNNAMED, Status::ChatGpt(PRO)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_retires_the_answer_after_a_live_sign_out() {
    for road in [Road::Move, Road::Payer] {
        changed_sign_in(road, FIRST, Status::SignedOut).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_retires_the_answer_when_another_provider_pays() {
    for road in [Road::Move, Road::Payer] {
        changed_sign_in(road, FIRST, Status::OtherProvider).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_move_asks_who_is_signed_in_before_an_unknown_charge_answer() {
    changed_sign_in(Road::Move, UNNAMED, Status::Key).await;
    changed_sign_in(Road::Move, FIRST, Status::Key).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_silence_keeps_the_charge_answer() {
    for road in [Road::Move, Road::Payer] {
        changed_sign_in(road, UNNAMED, Status::Silent).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unnamed_codex_starts_after_one_top_up_answer() {
    let core = core();
    let vendor = fake_vendor(&core, UNNAMED);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "target").await;
    account.catalogue(&["gpt-6.2-sol"]);
    trust_hooks(&core, &account);
    plan(&core, &project, &[(&account, None)], &[], true);
    let id = &account.id;
    ok(&owner
        .req("account.check_sign_in", json!({"account_id":id}))
        .await);
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":id,"overage":"unknown"}),
        )
        .await);
    read(&mut owner, &account).await;
    let before = listed(&mut owner, &account).await;
    assert!(before["sign_in"]["identity"].is_null());
    assert_eq!(before["extra_charges"]["ask_codex_top_up"], true);
    assert!(vendor.launches.try_recv().is_err());

    ok(&owner
        .req(
            "account.update",
            json!({"account_id":id,"codex_top_up":"off"}),
        )
        .await);
    let reads_before = vendor.sign_in_reads.load(Ordering::SeqCst);
    check(&core, Road::Payer, &project, &account, &account)
        .await
        .expect("the payer check keeps the answer to the one question");
    let started = start_codex(&mut owner, &project).await;
    assert_account(ok(&started), &account);
    let home = vendor
        .launches
        .recv_timeout(BOUND)
        .expect("the Codex agent started");
    assert_eq!(
        home.canonicalize().unwrap(),
        account.home.canonicalize().unwrap()
    );
    assert!(vendor.sign_in_reads.load(Ordering::SeqCst) > reads_before);
    let after = listed(&mut owner, &account).await;
    assert_eq!(after["overage"], "none");
    assert_eq!(after["extra_charges"]["codex_top_up"], "off");
    assert!(after["extra_charges"]["ask_codex_top_up"].is_null());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_start_reads_quota_once_after_the_person_answers_top_up_after_sign_out() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let vendor = fake_vendor(&core, FIRST);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "target").await;
    account.catalogue(&["gpt-6.2-sol"]);
    trust_hooks(&core, &account);
    plan(&core, &project, &[(&account, None)], &[], true);
    let id = &account.id;
    ok(&owner
        .req("account.check_sign_in", json!({"account_id":id}))
        .await);
    read(&mut owner, &account).await;
    let saved = || store(&core).lock().unwrap().account(id).unwrap().unwrap();
    assert!(saved().account.limits.is_some());
    let reads = || vendor.limit_reads.load(Ordering::SeqCst);
    let before = reads();

    *vendor.status.lock().unwrap() = Status::SignedOut;
    let refused = check(&core, Road::Payer, &project, &account, &account)
        .await
        .unwrap_err();
    assert_eq!(refused.details["skipped"]["reason"], "signed_out");
    assert!(saved().charges.codex_scope_broken());
    assert!(saved().account.limits.is_none());
    *vendor.status.lock().unwrap() = Status::ChatGpt(FIRST);
    let shown = listed(&mut owner, &account).await;
    assert_eq!(shown["extra_charges"]["ask_codex_top_up"], true, "{shown}");
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":id,"codex_top_up":"off"}),
        )
        .await);
    let healed = saved();
    assert!(!healed.charges.codex_scope_broken());
    assert!(healed.account.limits.is_none());
    assert_eq!(reads(), before, "no hand read before Start");
    assert!(vendor.launches.try_recv().is_err());

    let started = start_codex(&mut owner, &project).await;
    assert_eq!(reads() - before, 1, "one quota read on Start: {started}");
    assert_account(ok(&started), &account);
    let home = vendor.launches.recv_timeout(BOUND).expect("Codex started");
    assert_eq!(
        home.canonicalize().unwrap(),
        account.home.canonicalize().unwrap()
    );
    assert!(saved().account.limits.is_some());
    assert!(vendor.launches.try_recv().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_break_survives_restart_in_both_plan_reads_and_accepts_a_new_answer() {
    let mut core = core();
    let vendor = fake_vendor(&core, FIRST);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let source = Account::create_codex(&mut owner, "source").await;
    let target = Account::create_codex(&mut owner, "target").await;
    target.catalogue(&["gpt-6.2-sol"]);
    trust_hooks(&core, &target);
    plan(&core, &project, &[(&target, None)], &[], false);
    ok(&owner
        .req("account.check_sign_in", json!({"account_id":target.id}))
        .await);
    read(&mut owner, &target).await;
    let args = json!({"project_id": project, "target": "new_agent", "client": "codex"});

    let mut picker = directory_test_picker(&core).await;
    let preview = picker.req("account.plan.preview", args.clone()).await;
    assert_eq!(ok(&preview)["next"]["account_id"], target.id, "{preview}");
    *vendor.status.lock().unwrap() = Status::Key;
    assert_eq!(
        check(&core, Road::Move, &project, &source, &target)
            .await
            .unwrap_err()
            .code,
        ErrorCode::MeteredTarget
    );
    let preview = picker.req("account.plan.preview", args.clone()).await;
    assert_eq!(
        ok(&preview)["skipped"][0]["reason"],
        "billing_unverified",
        "{preview}"
    );
    assert_eq!(raw_charge_answer(&core, &target), "none");

    drop((owner, picker));
    core.restart();
    let mut owner = core.owner().await;
    let mut picker = directory_test_picker(&core).await;
    let editor = picker
        .req("account.plan.get", json!({"project_id":project}))
        .await;
    let preview = picker.req("account.plan.preview", args.clone()).await;
    assert_eq!(
        ok(&editor)["limits"][0]["account_id"],
        target.id,
        "{editor}"
    );
    assert_eq!(
        ok(&editor)["limits"][0]["unavailable"],
        "metered",
        "the editor must reject a broken charge scope after restart: {editor}"
    );
    assert_eq!(
        ok(&preview)["skipped"][0]["account_id"],
        target.id,
        "{preview}"
    );
    assert_eq!(
        ok(&preview)["skipped"][0]["reason"],
        "metered",
        "the preview must reject a broken charge scope after restart: {preview}"
    );
    assert_eq!(raw_charge_answer(&core, &target), "none");

    // New quota numbers still cannot give back the answer of the old sign-in.
    read(&mut owner, &target).await;
    assert_eq!(listed(&mut owner, &target).await["overage"], "unknown");
    *vendor.status.lock().unwrap() = Status::ChatGpt(FIRST);
    ok(&owner
        .req(
            "account.update",
            json!({"account_id":target.id,"overage":"none"}),
        )
        .await);
    assert_eq!(
        listed(&mut owner, &target).await["overage"],
        "none",
        "the person's new answer must count after the break"
    );
    read(&mut owner, &target).await;
    let preview = picker.req("account.plan.preview", args).await;
    assert_eq!(ok(&preview)["next"]["account_id"], target.id, "{preview}");
    assert_no_launch(&core);
    assert!(vendor.launches.try_recv().is_err());
}

fn raw_charge_answer(core: &Core, account: &Account) -> String {
    core.db()
        .query_row(
            "SELECT overage FROM accounts WHERE id = ?1",
            [&account.id],
            |row| row.get(0),
        )
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_named_for_another_roles_move_closes_a_cached_recovery_route() {
    let core = Core::start_fixture(
        FakeContainment::Cgroup,
        "recovery_confirm_ms = 5000
recovery_watch_ms = 300
recovery_tick_ms = 600000
",
        None,
    );
    let launches = fake_codex(&core);
    core.service().pty.test_queue_turn_gates();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let account = Account::create_codex(&mut owner, "first").await;
    let spare = Account::create_codex(&mut owner, "second").await;
    for row in [&account, &spare] {
        row.catalogue(&["gpt-6.2-sol"]);
        trust_hooks(&core, row);
        row.reading(&core, 20, now() + HOUR_MS);
    }
    plan(
        &core,
        &project,
        &[(&account, None), (&spare, None)],
        &[],
        false,
    );
    let started = super::super::start_codex(&mut owner, &project, &account, "recovering").await;
    let terminal = &started["terminal"];
    let launch = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&account, &launch);
    prove_codex(&core, terminal, &launch, false).await;
    codex_notify(&mut owner, terminal, &launch.session).await;
    let other = super::super::start_codex(&mut owner, &project, &spare, "other").await;
    let other_terminal = &other["terminal"];
    let other_launch = launches.recv_timeout(BOUND).unwrap();
    write_codex_rollout(&spare, &other_launch);
    prove_codex(&core, other_terminal, &other_launch, false).await;
    codex_notify(&mut owner, other_terminal, &other_launch.session).await;

    let role = &started["role"]["id"];
    ok(&owner
        .req(
            "role.recovery.set",
            json!({"role_id":role, "on_reboot":false,
        "on_reset":true, "on_crash":false, "authority":"ade", "expect_revision":0}),
        )
        .await);
    let reset = now() + HOUR_MS;
    account.reading(&core, 100, reset);
    check_gates(&core, &project);
    wait("the first generation stopped at its limit", || {
        core.db()
            .query_row(
                "SELECT end_reason FROM generations WHERE terminal_id = ?1 AND n = 1",
                [terminal["id"].as_str()],
                |row| row.get::<_, Option<String>>(0),
            )
            .unwrap()
    })
    .await;
    crate::supervisor::duty::tick(&core.service());

    // A manual move of the other role needs that generation's own limit completion.
    let other_rollout = spare.home.join("sessions/2026/12/18").join(format!(
        "rollout-2026-12-18T00-00-00-{}.jsonl",
        other_launch.session
    ));
    let mut rollout = fs::OpenOptions::new()
        .append(true)
        .open(other_rollout)
        .unwrap();
    let limit = json!({"message":"Fixture limit", "codex_error_info":"usage_limit_exceeded"});
    for (event, error, state) in [
        ("task_started", Value::Null, "running"),
        ("task_complete", limit, "at_limit"),
    ] {
        let line = json!({"type":"event_msg", "timestamp":timestamp(now()), "payload":{
            "type":event, "turn_id":"limit-turn", "error":error
        }});
        std::io::Write::write_all(&mut rollout, format!("{line}\n").as_bytes()).unwrap();
        wait("the other role's rollout state", || {
            (adapter(&core, other_terminal)?["binding"]["state"] == state).then_some(())
        })
        .await;
    }
    drop(rollout);
    spare.reading(&core, 100, reset);

    let route = core
        .service()
        .pty
        .park_recovery_route_of(role.as_str().unwrap());
    let after = now();
    wait("a later reading", || (now() > after).then_some(())).await;
    account.reading(&core, 20, reset + HOUR_MS);
    let service = core.service();
    let attempt = tokio::task::spawn_blocking(move || crate::supervisor::duty::tick(&service));
    if !route.parks_within(BOUND) {
        route.open();
        panic!("the recovery must hear ChatGPT before the other role's move");
    }
    fs::write(account.home.join(SIGNED_IN_WITH), "apiKey").unwrap();
    let moved = tokio::time::timeout(
        BOUND,
        owner.mutation(
            "account.move",
            json!({"terminal_id":other_terminal["id"],
                "expect_generation":1, "to_account_id":account.id}),
            Uuid::now_v7(),
        ),
    )
    .await;
    route.open();
    attempt.await.unwrap();
    let moved = moved.expect("the other role's move checks the key while recovery is parked");

    assert_eq!(moved["error"]["code"], "metered_target", "{moved}");
    let recovered = terminal_generation(&core, terminal, 2);
    let unexpected_launch = launches.try_recv();
    assert!(
        recovered.is_none() && unexpected_launch.is_err(),
        "the cached ChatGPT answer must not launch recovery after the key: {recovered:?}"
    );
    assert_eq!(listed(&mut owner, &account).await["overage"], "unknown");
    assert_eq!(raw_charge_answer(&core, &account), "none");
    assert_no_launch(&core);
}

async fn start_codex(owner: &mut Client, project: &str) -> Value {
    owner
        .mutation(
            "agent.start",
            json!({
                "project_id":project, "role":{"key":"worker","title":"worker"},
                "client":"codex", "model":"gpt-6.2-sol", "effort":"high",
                "cwd":{"kind":"project"}, "control":{"set":"worker"}
            }),
            Uuid::now_v7(),
        )
        .await
}

async fn changed_sign_in(road: Road, previous: ChatGpt, live: Status) {
    let core = core();
    let vendor = fake_vendor(&core, previous);
    let mut owner = core.owner().await;
    let project = core.project("team");
    let source = Account::create_codex(&mut owner, "source").await;
    let target = Account::create_codex(&mut owner, "target").await;
    target.catalogue(&["gpt-6.2-sol"]);
    trust_hooks(&core, &target);
    plan(
        &core,
        &project,
        &[(&source, None), (&target, None)],
        &[],
        true,
    );
    let id = &target.id;
    ok(&owner
        .req("account.check_sign_in", json!({"account_id":id}))
        .await);
    read(&mut owner, &target).await;
    let before = listed(&mut owner, &target).await;
    let saved_sign_in = || {
        store(&core)
            .lock()
            .unwrap()
            .account(id)
            .unwrap()
            .unwrap()
            .account
            .sign_in
    };
    assert_eq!(before["sign_in"]["identity"], json!(previous.email));
    assert_eq!(before["overage"], "none");
    assert_eq!(before["extra_charges"]["codex_top_up"], "off");
    assert_eq!(before["extra_charges"]["last_known"]["overage"], "none");

    // A live look at the same sign-in keeps the answer.
    let same = check(&core, road, &project, &source, &target).await;
    assert!(same.is_ok(), "{road:?}: {same:?}");
    assert_eq!(listed(&mut owner, &target).await["overage"], "none");

    let signed_in_before = saved_sign_in();
    *vendor.status.lock().unwrap() = live;
    let reads_before = vendor.sign_in_reads.load(Ordering::SeqCst);
    let changed = check(&core, road, &project, &source, &target).await;
    assert!(vendor.sign_in_reads.load(Ordering::SeqCst) > reads_before);
    let after = listed(&mut owner, &target).await;
    if matches!(live, Status::Silent) {
        assert!(changed.is_err());
        assert_eq!(
            after["overage"], "none",
            "silence must keep the charge answer"
        );
        assert_eq!(after["extra_charges"]["codex_top_up"], "off");
        assert_eq!(saved_sign_in(), signed_in_before);
        *vendor.status.lock().unwrap() = Status::ChatGpt(previous);
        check(&core, road, &project, &source, &target)
            .await
            .expect("the same ChatGPT sign-in keeps the answer after silence");
        if matches!(road, Road::Move) {
            ok(&owner
                .req(
                    "account.update",
                    json!({"account_id":id,"overage":"unknown"}),
                )
                .await);
            *vendor.status.lock().unwrap() = Status::Silent;
            let reads_before = vendor.sign_in_reads.load(Ordering::SeqCst);
            let refused = check(&core, Road::MoveByCore, &project, &source, &target)
                .await
                .unwrap_err();
            assert_eq!(refused.code, ErrorCode::MeteredTarget);
            assert!(!no_answer(&refused));
            assert!(vendor.sign_in_reads.load(Ordering::SeqCst) > reads_before);
        }
        return;
    }
    assert_eq!(
        after["overage"], "unknown",
        "a live Codex identity change must retire the previous no-charge answer"
    );
    assert!(after["extra_charges"]["last_known"].is_null());
    assert!(after["extra_charges"]["codex_top_up"].is_null());

    let refusal = changed.unwrap_err();
    if let Status::ChatGpt(live) = live {
        assert_eq!(after["sign_in"]["identity"], json!(live.email));
        assert_eq!(after["sign_in"]["plan"], live.plan);
        match road {
            Road::Payer => assert_eq!(refusal.details["skipped"]["reason"], "metered"),
            Road::Move | Road::MoveByCore => assert_eq!(refusal.code, ErrorCode::MeteredTarget),
        }
    } else {
        assert_eq!(raw_charge_answer(&core, &target), "none");
        assert_eq!(saved_sign_in(), signed_in_before);
        if matches!(live, Status::SignedOut) {
            assert_eq!(refusal.details["skipped"]["reason"], "signed_out");
        }
        if matches!(live, Status::Key) {
            assert_eq!(refusal.code, ErrorCode::MeteredTarget);
            assert!(
                after["extra_charges"]["ask_codex_top_up"].is_null(),
                "{after}"
            );
            *vendor.status.lock().unwrap() = Status::Silent;
            let silent = check(&core, Road::MoveByCore, &project, &source, &target)
                .await
                .unwrap_err();
            assert_eq!(silent.code, ErrorCode::MeteredTarget);
            assert!(!no_answer(&silent));
            assert!(vendor.launches.try_recv().is_err());
            assert_eq!(listed(&mut owner, &target).await["overage"], "unknown");
            *vendor.status.lock().unwrap() = Status::SignedOut;
            let signed_out = check(&core, road, &project, &source, &target)
                .await
                .unwrap_err();
            assert_eq!(
                signed_out
                    .details
                    .get("skipped")
                    .and_then(|skipped| skipped.get("reason"))
                    .and_then(Value::as_str),
                Some("signed_out"),
                "a key followed by signed-out must report sign-in before asking about charges: {signed_out:?}"
            );
            assert_eq!(saved_sign_in(), signed_in_before);
        }
        *vendor.status.lock().unwrap() = Status::ChatGpt(previous);
        if matches!(live, Status::Key) {
            let reads_before = vendor.sign_in_reads.load(Ordering::SeqCst);
            let refused = check(&core, road, &project, &source, &target)
                .await
                .unwrap_err();
            assert_eq!(refused.code, ErrorCode::MeteredTarget);
            assert!(vendor.sign_in_reads.load(Ordering::SeqCst) > reads_before);
            assert_eq!(
                raw_charge_answer(&core, &target),
                "unknown",
                "ChatGPT signing in again must not revive the previous no-charge answer"
            );
        }
        if matches!(live, Status::SignedOut) {
            plan(&core, &project, &[(&target, None)], &[], true);
            let reads_before = vendor.limit_reads.load(Ordering::SeqCst);
            let refused = start_codex(&mut owner, &project).await;
            assert_eq!(refused["ok"], false, "{refused}");
            assert!(vendor.launches.try_recv().is_err());
            assert!(vendor.limit_reads.load(Ordering::SeqCst) > reads_before);
            let checked = listed(&mut owner, &target).await;
            assert_eq!(checked["extra_charges"]["ask_codex_top_up"], true);
        }
    }
    read(&mut owner, &target).await;
    let checked = listed(&mut owner, &target).await;
    assert_eq!(checked["overage"], "unknown");
    assert_eq!(checked["extra_charges"]["ask_codex_top_up"], true);
    if matches!(live, Status::Key) {
        ok(&owner
            .req(
                "account.update",
                json!({"account_id":id,"overage":"possible"}),
            )
            .await);
        *vendor.status.lock().unwrap() = Status::SignedOut;
        let reads_before = vendor.sign_in_reads.load(Ordering::SeqCst);
        let known_charge = check(&core, road, &project, &source, &target)
            .await
            .unwrap_err();
        assert_eq!(known_charge.code, ErrorCode::MeteredTarget);
        assert_eq!(vendor.sign_in_reads.load(Ordering::SeqCst), reads_before);
    }
}

async fn check(
    core: &Core,
    road: Road,
    project: &str,
    source: &Account,
    target: &Account,
) -> Result<(), Error<ErrorCode>> {
    let row = store(core)
        .lock()
        .unwrap()
        .account(&target.id)
        .unwrap()
        .unwrap();
    let service = core.service();
    let cwd = core.root.path().join("team");
    let (project, source, target) = (project.to_owned(), source.id.clone(), target.id.clone());
    tokio::task::spawn_blocking(move || {
        let env = service.platform.shells.base_environment(false).unwrap().env;
        let billing = BillingCheck {
            env: &env,
            codex_openai_thread: true,
        };
        match road {
            Road::Payer => service.check_payer(&row, &cwd, billing),
            Road::Move | Road::MoveByCore => service
                .admit_managed_move_target(&TargetRequest {
                    role_key: "fixture-role",
                    source: &source,
                    target: &target,
                    client: AccountClient::Codex,
                    cwd: &cwd,
                    project: Some(&project),
                    confirm_spend: false,
                    billing: matches!(road, Road::MoveByCore).then_some(billing),
                    permission: crate::wire::agents::RolePermission::default(),
                    by_hand: matches!(road, Road::Move),
                    by_agent: false,
                })
                .map(|_| ()),
        }
    })
    .await
    .unwrap()
}

struct Vendor {
    status: Arc<Mutex<Status>>,
    sign_in_reads: Arc<AtomicUsize>,
    limit_reads: Arc<AtomicUsize>,
    launches: mpsc::Receiver<PathBuf>,
}

fn fake_vendor(core: &Core, initial: ChatGpt) -> Vendor {
    let program = core.root.path().canonicalize().unwrap().join("bin/codex");
    fs::write(&program, "fixture Codex executable").unwrap();
    let status = Arc::new(Mutex::new(Status::ChatGpt(initial)));
    let sign_in_reads = Arc::new(AtomicUsize::new(0));
    let limit_reads = Arc::new(AtomicUsize::new(0));
    let (send, launches) = mpsc::channel();
    let live = status.clone();
    let count = sign_in_reads.clone();
    let count_limits = limit_reads.clone();
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"codex-cli 0.177.0\n").unwrap();
                return;
            }
            if args.last().map(String::as_str) != Some("app-server") {
                let home = ctx.environment().get(OsStr::new("CODEX_HOME")).unwrap();
                send.send(PathBuf::from(home)).unwrap();
                while let Ok(Event::Input(_) | Event::Resize(_) | Event::Tick) =
                    ctx.next_event(true, BOUND)
                {}
                return;
            }
            let mut buffer = Vec::new();
            while let Some(request) = protocol_line(&ctx, &mut buffer) {
                let result = match request["method"].as_str().unwrap() {
                    "initialize" => json!({"userAgent":"fixture"}),
                    "account/read" => {
                        count.fetch_add(1, Ordering::SeqCst);
                        match *live.lock().unwrap() {
                            Status::ChatGpt(status) => json!({
                                "account":{"type":"chatgpt","planType":status.plan,"email":status.email},
                                "requiresOpenaiAuth":true
                            }),
                            Status::Key => json!({"account":{"type":"apiKey"},"requiresOpenaiAuth":true}),
                            Status::SignedOut => json!({"account":null,"requiresOpenaiAuth":true}),
                            Status::OtherProvider => json!({"account":null,"requiresOpenaiAuth":false}),
                            Status::Silent => return,
                        }
                    }
                    "config/read" => codex_settings(&ctx).unwrap(),
                    "account/rateLimits/read" => {
                        count_limits.fetch_add(1, Ordering::SeqCst);
                        let mut reading: Value = serde_json::from_str(CODEX_LIMITS).unwrap();
                        reading["rateLimits"]["credits"] =
                            json!({"hasCredits":false,"balance":"0","unlimited":false});
                        for name in ["primary", "secondary"] {
                            if let Some(window) = reading["rateLimits"][name].as_object_mut() {
                                window.insert("resetsAt".into(), json!(now() / 1000 + 3600));
                            }
                        }
                        reading
                    }
                    _ => continue,
                };
                let reply = json!({"id": request["id"], "result": result});
                if ctx.write_out(format!("{reply}\n").as_bytes()).is_err() {
                    return;
                }
            }
        }),
    );
    Vendor {
        status,
        sign_in_reads,
        limit_reads,
        launches,
    }
}
