use super::super::{holds::store, paid_sign_in::trust_hooks};
use super::*;
use crate::{
    accounts::moves::{BillingCheck, TargetRequest},
    wire::common::{Error, ErrorCode},
};

const FIRST: &str = "first@example.invalid";
const SECOND: &str = "second@example.invalid";

#[derive(Debug, Clone, Copy)]
enum Road {
    Move,
    Payer,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_move_retires_no_extra_charges_for_another_chatgpt_account() {
    changed_sign_in(Road::Move, Some(FIRST), Some(SECOND)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_payer_retires_no_extra_charges_for_another_chatgpt_account() {
    changed_sign_in(Road::Payer, Some(FIRST), Some(SECOND)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_requires_top_up_confirmation_when_the_live_identity_is_missing() {
    for road in [Road::Move, Road::Payer] {
        for previous in [Some(FIRST), None] {
            changed_sign_in(road, previous, None).await;
        }
    }
}

async fn changed_sign_in(road: Road, previous: Option<&'static str>, live: Option<&'static str>) {
    let core = core();
    let identity = Arc::new(Mutex::new(previous));
    let sign_in_reads = Arc::new(AtomicUsize::new(0));
    fake_vendor(&core, identity.clone(), sign_in_reads.clone());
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
    ok(&owner
        .req("account.check_sign_in", json!({"account_id":target.id}))
        .await);
    if previous.is_none() {
        // The owner answered after the check of this unnamed sign-in.
        ok(&owner
            .req(
                "account.update",
                json!({"account_id":target.id,"overage":"none"}),
            )
            .await);
    }
    read(&mut owner, &target).await;
    let before = listed(&mut owner, &target).await;
    assert_eq!(before["sign_in"]["identity"], json!(previous));
    assert_eq!(before["overage"], "none");
    assert_eq!(before["extra_charges"]["codex_top_up"], "off");
    assert_eq!(before["extra_charges"]["last_known"]["overage"], "none");

    // A live check of the same ChatGPT account preserves the answer and can proceed.
    if previous.is_some() {
        let same = check(&core, road, &project, &source, &target).await;
        assert!(same.is_ok(), "{same:?}");
        assert_eq!(listed(&mut owner, &target).await["overage"], "none");
    }

    *identity.lock().unwrap() = live;
    let reads_before = sign_in_reads.load(Ordering::SeqCst);
    let changed = check(&core, road, &project, &source, &target).await;
    assert!(sign_in_reads.load(Ordering::SeqCst) > reads_before);
    let after = listed(&mut owner, &target).await;
    assert_eq!(
        after["overage"], "unknown",
        "a live Codex identity change must retire the previous no-charge answer"
    );
    assert_eq!(after["sign_in"]["identity"], json!(live));
    assert!(after["extra_charges"]["last_known"].is_null());
    assert!(after["extra_charges"]["codex_top_up"].is_null());
    let refusal = changed.unwrap_err();
    match road {
        Road::Payer => assert_eq!(refusal.details["skipped"]["reason"], "metered"),
        Road::Move => assert_eq!(refusal.code, ErrorCode::MeteredTarget),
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

fn fake_vendor(
    core: &Core,
    identity: Arc<Mutex<Option<&'static str>>>,
    sign_in_reads: Arc<AtomicUsize>,
) {
    let program = core.root.path().canonicalize().unwrap().join("bin/codex");
    fs::write(&program, "fixture Codex executable").unwrap();
    core.machine.register_program(
        program,
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"codex-cli 0.177.0\n").unwrap();
                return;
            }
            assert_eq!(args.last().map(String::as_str), Some("app-server"));
            let mut buffer = Vec::new();
            while let Some(request) = protocol_line(&ctx, &mut buffer) {
                let result = match request["method"].as_str().unwrap() {
                    "initialize" => json!({"userAgent":"fixture"}),
                    "account/read" => {
                        sign_in_reads.fetch_add(1, Ordering::SeqCst);
                        let mut account = json!({"type":"chatgpt","planType":"plus"});
                        if let Some(email) = *identity.lock().unwrap() {
                            account["email"] = json!(email);
                        }
                        json!({
                            "account":account,
                            "requiresOpenaiAuth":true
                        })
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
}
