use super::super::{holds::store, paid_sign_in::trust_hooks};
use super::*;
use crate::{
    accounts::moves::{BillingCheck, TargetRequest, no_answer},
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
        assert_eq!(saved_sign_in(), signed_in_before);
        if matches!(live, Status::SignedOut) {
            assert_eq!(refusal.details["skipped"]["reason"], "signed_out");
        }
        if matches!(live, Status::Key) {
            assert_eq!(refusal.code, ErrorCode::MeteredTarget);
            *vendor.status.lock().unwrap() = Status::SignedOut;
            let signed_out = check(&core, road, &project, &source, &target)
                .await
                .unwrap_err();
            assert_eq!(
                signed_out.details["skipped"]["reason"], "signed_out",
                "a key followed by signed-out must report sign-in before asking about charges"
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
