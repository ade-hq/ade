//! Hosted Windows cases with the usage switch open in this proof build.
use super::*;
use crate::{
    accounts::{
        gate::Gates,
        moves::{BillingCheck, TargetRequest},
    },
    wire::accounts::{AccountSignIn, MoveSkipReason, SignInState},
};

pub(in crate::ipc::control::tests::account_plan) const ALIAS: &str = "custom-review";

fn core_with_no_policy() -> Core {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let policy = core
        .program_files
        .as_ref()
        .unwrap()
        .join("ClaudeCode/managed-settings.json");
    fs::remove_file(policy).unwrap();
    core
}

pub(in crate::ipc::control::tests::account_plan) fn registry_policy(core: &Core, managed: bool) {
    core.machine
        .set_faults(|faults| faults.claude_registry_policy_seen = managed);
}

pub(in crate::ipc::control::tests::account_plan) fn keep_alias(core: &Core, account: &Account) {
    let service = core.service();
    let handle = service.store_handle().unwrap();
    let row = handle
        .lock()
        .unwrap()
        .account(&account.id)
        .unwrap()
        .unwrap();
    let cache = service.platform.paths.dirs().cache.join("model-lists");
    fs::create_dir_all(&cache).unwrap();
    fs::write(
        cache.join(format!("{}.json", account.id)),
        json!({
            "home": row.file_id, "path": row.canonical.as_path(), "read_at": now(),
            "models": [{"id": ALIAS, "resolved_id": OPUS}], "default": null,
        })
        .to_string(),
    )
    .unwrap();
    let names = service.claude_names(&row);
    assert!(
        names.iter().any(|name| name.id == ALIAS),
        "ordinary view must warm policy absence: {names:?}"
    );
}

fn move_target(core: &Core, pair: &Pair, model: Option<&str>) -> Option<Value> {
    let service = core.service();
    let env = service.platform.shells.base_environment(false).unwrap().env;
    let request = TargetRequest {
        role_key: "worker",
        source: &pair.first.id,
        target: &pair.second.id,
        client: AccountClient::ClaudeCode,
        cwd: &core.root.path().join("team"),
        project: Some(&pair.project),
        confirm_spend: false,
        billing: Some(BillingCheck {
            env: &env,
            codex_openai_thread: false,
        }),
        permission: Default::default(),
        model,
        asked: false,
    };
    service
        .admit_managed_move_target(&request)
        .err()
        .map(|error| json!(error))
}

pub(in crate::ipc::control::tests::account_plan) fn install_client(
    core: &mut Core,
    questions: Arc<AtomicUsize>,
) {
    let (send, launches) = mpsc::channel();
    core.launches = launches;
    core.machine.register_program(
        core.root.path().canonicalize().unwrap().join("bin/claude"),
        Arc::new(move |ctx: ProcCtx, args| {
            if args == ["--version"] {
                ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap();
            } else if args == ["auth", "status"] {
                let home = ctx
                    .environment()
                    .get(OsStr::new("CLAUDE_CONFIG_DIR"))
                    .map(PathBuf::from);
                ctx.write_out(
                    json!({"authMethod": "claude.ai", "configDirectory": home})
                        .to_string()
                        .as_bytes(),
                )
                .unwrap();
            } else if claude_answers::asked(&args) {
                questions.fetch_add(1, Ordering::SeqCst);
                claude_answers::nobody(&ctx);
            } else {
                let session = args
                    .windows(2)
                    .find(|pair| matches!(pair[0].as_str(), "--session-id" | "--resume"))
                    .unwrap()[1]
                    .clone();
                send.send(Launch {
                    pid: ctx.pid(),
                    env: ctx.environment().clone(),
                    session,
                    args,
                    input_bytes: Default::default(),
                })
                .unwrap();
                while let Ok(event) = ctx.next_event(true, BOUND) {
                    match event {
                        Event::Input(bytes) if bytes.trim_ascii() == b"exit" => {
                            ctx.exit(1);
                            return;
                        }
                        Event::Signal(_) | Event::Eof => break,
                        _ => {}
                    }
                }
            }
        }),
    );
}

pub(in crate::ipc::control::tests::account_plan) fn signed_in(core: &Core, account: &Account) {
    let state = AccountSignIn {
        state: SignInState::SignedIn,
        method: Some("claude.ai".into()),
        ..AccountSignIn::default()
    };
    assert_eq!(
        core.db()
            .execute(
                "UPDATE accounts SET sign_in = ?2 WHERE id = ?1",
                params![account.id, serde_json::to_string(&state).unwrap()],
            )
            .unwrap(),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_windows_manual_gate_sees_policy_appear_and_disappear_within_a_minute() {
    let mut core = core_with_no_policy();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let questions = Arc::new(AtomicUsize::new(0));
    install_client(&mut core, questions.clone());
    keep_alias(&core, &pair.first);
    let since = Instant::now();
    core.db()
        .execute(
            "DELETE FROM account_readings WHERE account_id = ?1",
            [&pair.first.id],
        )
        .unwrap();

    registry_policy(&core, true);
    let service = core.service();
    let gates = || service.check_gates_on(&pair.first.id, Some(&pair.project), None, Gates::Asked);
    gates().expect("the unknown vendor gate is waived for this managed account");
    assert_eq!(questions.load(Ordering::SeqCst), 0);

    registry_policy(&core, false);
    let refusal = gates().expect_err("the unknown vendor gate holds after policy is removed");
    assert_eq!(refusal.details["reason"], "vendor_limit_unknown");
    assert!(since.elapsed() < Duration::from_secs(60));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_windows_core_move_counts_the_full_week_after_policy_appears() {
    let core = core_with_no_policy();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    signed_in(&core, &pair.second);
    fable_week(&core, &pair.second, (100, now() + 48 * HOUR), None);
    keep_alias(&core, &pair.second);
    // The marker makes a question ineligible without changing the subscription billing route.
    let since = Instant::now();
    registry_policy(&core, true);
    let refusal = move_target(&core, &pair, Some(ALIAS)).expect("no core move on an unknown model");
    assert_eq!(
        refusal["details"]["skipped"]["reason"],
        json!(MoveSkipReason::ReadingFull)
    );
    assert!(since.elapsed() < Duration::from_secs(60));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_windows_core_move_asks_again_after_policy_disappears() {
    let mut core = core_with_no_policy();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    signed_in(&core, &pair.second);
    fable_week(&core, &pair.second, (20, now() + 48 * HOUR), Some(now()));
    let questions = Arc::new(AtomicUsize::new(0));
    install_client(&mut core, questions.clone());
    let since = Instant::now();
    registry_policy(&core, true);
    assert_eq!(move_target(&core, &pair, Some(OPUS)), None);
    assert_eq!(questions.load(Ordering::SeqCst), 0);

    registry_policy(&core, false);
    let refusal =
        move_target(&core, &pair, Some(OPUS)).expect("a signed-out target cannot take a move");
    assert_eq!(
        refusal["details"]["skipped"]["reason"],
        json!(MoveSkipReason::SignedOut)
    );
    assert_eq!(questions.load(Ordering::SeqCst), 1);
    assert!(since.elapsed() < Duration::from_secs(60));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_windows_recovery_counts_the_full_week_after_policy_appears() {
    let mut core = core_with_no_policy();
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let questions = Arc::new(AtomicUsize::new(0));
    install_client(&mut core, questions.clone());
    signed_in(&core, &pair.first);
    signed_in(&core, &pair.second);
    keep_alias(&core, &pair.first);
    let started = start_on(
        &mut owner,
        &pair.project,
        "worker",
        Some(ALIAS),
        Some(&pair.first),
    )
    .await;
    let started = ok(&started);
    let terminal = &started["terminal"];
    let launch = last_launch(&core);
    let _peer = verified_claude(&core, terminal, &launch, false).await;
    let id = started["role"]["id"].as_str().unwrap();
    ok(&owner
        .req(
            "role.recovery.set",
            json!({
                "role_id": id, "on_reboot": false, "on_crash": true, "on_reset": false,
                "authority": "ade", "expect_revision": 0,
            }),
        )
        .await);
    fable_week(&core, &pair.first, (100, now() + 48 * HOUR), None);
    pair.second.reading(&core, 100, now() + HOUR);
    let since = Instant::now();
    registry_policy(&core, true);
    core.service()
        .pty
        .test_type(terminal["id"].as_str().unwrap(), b"exit\r");
    let (reason, attempts): (String, i64) = wait("a recovery waits before spawning", || {
        core.db()
            .query_row(
                "SELECT wait_reason, attempts FROM recovery_episodes
             WHERE role_id = ?1 AND state = 'waiting' AND wait_reason IS NOT NULL",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .ok()
    })
    .await;
    assert!(matches!(reason.as_str(), "reading" | "limit"), "{reason}");
    assert_eq!(attempts, 0);
    assert_no_launch(&core);
    assert_eq!(questions.load(Ordering::SeqCst), 0);
    assert!(since.elapsed() < Duration::from_secs(60));
}
