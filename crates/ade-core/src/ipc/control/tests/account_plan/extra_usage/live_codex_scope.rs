use super::super::{holds::store, paid_sign_in::trust_hooks};
use super::*;
use crate::{
    accounts::moves::{BillingCheck, TargetRequest},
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
enum Road {
    Move,
    Payer,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_move_retires_no_extra_charges_for_another_chatgpt_account() {
    changed_sign_in(Road::Move, FIRST, Some(SECOND)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_payer_retires_no_extra_charges_for_another_chatgpt_account() {
    changed_sign_in(Road::Payer, FIRST, Some(SECOND)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_retires_the_answer_when_the_identity_appears_or_disappears() {
    for road in [Road::Move, Road::Payer] {
        changed_sign_in(road, FIRST, Some(UNNAMED)).await;
        changed_sign_in(road, UNNAMED, Some(FIRST)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_retires_the_answer_when_the_plan_kind_changes() {
    for road in [Road::Move, Road::Payer] {
        changed_sign_in(road, UNNAMED, Some(PRO)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_retires_the_answer_after_a_live_sign_out() {
    for road in [Road::Move, Road::Payer] {
        changed_sign_in(road, FIRST, None).await;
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
    let start = json!({
        "project_id":project, "role":{"key":"worker","title":"worker"},
        "client":"codex", "model":"gpt-6.2-sol", "effort":"high",
        "cwd":{"kind":"project"}, "control":{"set":"worker"}
    });
    let started = owner.mutation("agent.start", start, Uuid::now_v7()).await;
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

async fn changed_sign_in(road: Road, previous: ChatGpt, live: Option<ChatGpt>) {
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
    assert_eq!(before["sign_in"]["identity"], json!(previous.email));
    assert_eq!(before["overage"], "none");
    assert_eq!(before["extra_charges"]["codex_top_up"], "off");
    assert_eq!(before["extra_charges"]["last_known"]["overage"], "none");

    // A live look at the same sign-in keeps the answer.
    let same = check(&core, road, &project, &source, &target).await;
    assert!(same.is_ok(), "{road:?}: {same:?}");
    assert_eq!(listed(&mut owner, &target).await["overage"], "none");

    *vendor.status.lock().unwrap() = live;
    let reads_before = vendor.sign_in_reads.load(Ordering::SeqCst);
    let changed = check(&core, road, &project, &source, &target).await;
    assert!(vendor.sign_in_reads.load(Ordering::SeqCst) > reads_before);
    let after = listed(&mut owner, &target).await;
    assert_eq!(
        after["overage"], "unknown",
        "a live Codex identity change must retire the previous no-charge answer"
    );
    assert!(after["extra_charges"]["last_known"].is_null());
    assert!(after["extra_charges"]["codex_top_up"].is_null());

    let refusal = changed.unwrap_err();
    if let Some(live) = live {
        assert_eq!(after["sign_in"]["identity"], json!(live.email));
        assert_eq!(after["sign_in"]["plan"], live.plan);
        match road {
            Road::Payer => assert_eq!(refusal.details["skipped"]["reason"], "metered"),
            Road::Move => assert_eq!(refusal.code, ErrorCode::MeteredTarget),
        }
    } else {
        assert_eq!(after["sign_in"]["state"], "signed_out");
        assert_eq!(refusal.details["skipped"]["reason"], "signed_out");
        *vendor.status.lock().unwrap() = Some(previous);
        ok(&owner
            .req("account.check_sign_in", json!({"account_id":id}))
            .await);
    }
    read(&mut owner, &target).await;
    let checked = listed(&mut owner, &target).await;
    assert_eq!(checked["overage"], "unknown");
    assert_eq!(checked["extra_charges"]["ask_codex_top_up"], true);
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
            Road::Move => service
                .admit_managed_move_target(&TargetRequest {
                    role_key: "fixture-role",
                    source: &source,
                    target: &target,
                    client: AccountClient::Codex,
                    cwd: &cwd,
                    project: Some(&project),
                    confirm_spend: false,
                    billing: None,
                    permission: crate::wire::agents::RolePermission::default(),
                    by_hand: true,
                    by_agent: false,
                })
                .map(|_| ()),
        }
    })
    .await
    .unwrap()
}

struct Vendor {
    status: Arc<Mutex<Option<ChatGpt>>>,
    sign_in_reads: Arc<AtomicUsize>,
    launches: mpsc::Receiver<PathBuf>,
}

fn fake_vendor(core: &Core, initial: ChatGpt) -> Vendor {
    let program = core.root.path().canonicalize().unwrap().join("bin/codex");
    fs::write(&program, "fixture Codex executable").unwrap();
    let status = Arc::new(Mutex::new(Some(initial)));
    let sign_in_reads = Arc::new(AtomicUsize::new(0));
    let (send, launches) = mpsc::channel();
    let live = status.clone();
    let count = sign_in_reads.clone();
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
                        let account = live.lock().unwrap().map_or(Value::Null, |status| {
                            json!({"type":"chatgpt","planType":status.plan,"email":status.email})
                        });
                        json!({"account":account,"requiresOpenaiAuth":true})
                    }
                    "config/read" => codex_settings(&ctx).unwrap(),
                    "account/rateLimits/read" => {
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
        launches,
    }
}
