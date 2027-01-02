use super::{all_accounts::works_on_all, *};

mod live_codex_scope;
mod review;
mod vendor_cutoff;

pub(super) const HOUR_MS: i64 = 3_600_000;

const CODEX_LIMITS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/limits-parity/codex-rate-limits.json"
));

const CLAUDE_LIMITS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/claude/question.json"
));

#[derive(Clone)]
enum ClaudeReply {
    Enabled(Value),
    Missing,
    Organisation,
    Silent,
    Held {
        release: Arc<AtomicBool>,
        enabled: bool,
    },
}

struct ClaudeProbe {
    reply: Mutex<ClaudeReply>,
    reads: AtomicUsize,
    launches: AtomicUsize,
    auth_silent: AtomicBool,
    auth_method: Mutex<&'static str>,
}

fn claude_probe(core: &Core, reply: ClaudeReply) -> Arc<ClaudeProbe> {
    let probe = Arc::new(ClaudeProbe {
        reply: Mutex::new(reply),
        reads: AtomicUsize::new(0),
        launches: AtomicUsize::new(0),
        auth_silent: AtomicBool::new(false),
        auth_method: Mutex::new("claude.ai"),
    });
    let vendor = probe.clone();
    let registrations = claude_answers::Registrations::default();
    core.machine.register_program(
        core.root.path().canonicalize().unwrap().join("bin/claude"),
        Arc::new(move |ctx: ProcCtx, args| {
            let words: Vec<_> = args.iter().map(String::as_str).collect();
            match words.as_slice() {
                ["--version"] => ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap(),
                ["auth", "status"] | ["--safe-mode", "auth", "status"] => {
                    registrations.status(&ctx);
                    if vendor.auth_silent.load(Ordering::SeqCst) {
                        return;
                    }
                    let folder = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                    let status = json!({
                        "authMethod":*vendor.auth_method.lock().unwrap(), "subscriptionType":"max",
                        "configDirectory":folder.map(PathBuf::from),
                    });
                    ctx.write_out(status.to_string().as_bytes()).unwrap();
                }
                ["mcp", "serve"] => claude_answers::answer(&ctx),
                ["--safe-mode", ..] if registrations.open(&ctx) => {
                    // Registration has a signed-in reply from before the evidence field existed.
                    let request = protocol_line(&ctx, &mut Vec::new()).unwrap();
                    send_claude_reply(&ctx, &request, ClaudeReply::Missing);
                }
                ["--safe-mode", ..] => {
                    let request = protocol_line(&ctx, &mut Vec::new()).unwrap();
                    assert_eq!(request["request"]["subtype"], "get_usage");
                    vendor.reads.fetch_add(1, Ordering::SeqCst);
                    let reply = vendor.reply.lock().unwrap().clone();
                    send_claude_reply(&ctx, &request, reply);
                }
                _ if words.contains(&"--session-id") => {
                    vendor.launches.fetch_add(1, Ordering::SeqCst);
                    while matches!(
                        ctx.next_event(true, BOUND),
                        Ok(Event::Input(_) | Event::Tick | Event::Resize(_))
                    ) {}
                }
                _ => panic!("unexpected Claude launch: {args:?}"),
            }
        }),
    );
    probe
}

pub(super) fn recorded_claude_reply(
    limits: claude_answers::Limits,
    enabled: Value,
) -> (Value, Value) {
    let (mut answer, kept) = limits.told();
    let recorded: Value = serde_json::from_str(CLAUDE_LIMITS).unwrap();
    let extra = &mut answer["response"]["response"]["rate_limits"]["extra_usage"];
    *extra = recorded["good"]["response"]["response"]["rate_limits"]["extra_usage"].clone();
    extra["is_enabled"] = enabled;
    (answer, kept)
}

fn send_claude_reply(ctx: &ProcCtx, request: &Value, reply: ClaudeReply) {
    let reply = match reply {
        ClaudeReply::Held { release, enabled } => {
            while !release.load(Ordering::SeqCst) {
                if !matches!(ctx.sleep(Duration::from_millis(20)), Ok(None)) {
                    return;
                }
            }
            ClaudeReply::Enabled(json!(enabled))
        }
        reply => reply,
    };
    let limits = claude_answers::Limits::recorded(now());
    let (mut answer, kept) = match &reply {
        ClaudeReply::Enabled(value) => recorded_claude_reply(limits, value.clone()),
        ClaudeReply::Organisation => recorded_claude_reply(limits, json!(false)),
        _ => limits.told(),
    };
    let body = &mut answer["response"]["response"];
    match reply {
        ClaudeReply::Enabled(_) => {}
        ClaudeReply::Missing => {
            body["rate_limits"]
                .as_object_mut()
                .unwrap()
                .remove("extra_usage");
        }
        ClaudeReply::Organisation => body["subscription_type"] = json!("team"),
        ClaudeReply::Silent => return,
        ClaudeReply::Held { .. } => unreachable!("held reply has been released"),
    }
    claude_answers::keep(ctx, kept);
    claude_answers::reply(ctx, request, answer);
}

pub(super) fn codex_probe(core: &Core, credits: Value) -> Arc<AtomicUsize> {
    let program = core.root.path().canonicalize().unwrap().join("bin/codex");
    fs::write(&program, "fixture Codex executable").unwrap();
    let requests = Arc::new(AtomicUsize::new(0));
    let count = requests.clone();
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
                        if ctx
                            .environment()
                            .get(OsStr::new("CODEX_HOME"))
                            .is_some_and(|home| Path::new(home).join("no-status-answer").exists())
                        {
                            return;
                        }
                        let mut status = codex_account(&ctx);
                        status["account"]["email"] = json!("same-person@example.invalid");
                        status
                    }
                    "config/read" => codex_settings(&ctx).unwrap(),
                    "account/rateLimits/read" => {
                        count.fetch_add(1, Ordering::SeqCst);
                        let mut recorded: Value = serde_json::from_str(CODEX_LIMITS).unwrap();
                        recorded["rateLimits"]["credits"] = credits.clone();
                        for name in ["primary", "secondary"] {
                            if let Some(window) = recorded["rateLimits"][name].as_object_mut() {
                                window.insert("resetsAt".into(), json!(now() / 1000 + 3600));
                            }
                        }
                        recorded
                    }
                    _ => continue,
                };
                let reply = json!({"id":request["id"], "result":result});
                if ctx.write_out(format!("{reply}\n").as_bytes()).is_err() {
                    return;
                }
            }
        }),
    );
    requests
}

fn core() -> Core {
    Core::start_fixture(
        FakeContainment::Cgroup,
        "reading_min_interval_ms = 1\n",
        Some(SAFE_CLAUDE_MANAGED_SETTINGS),
    )
}

async fn register(
    core: &Core,
    owner: &mut Client,
    client: AccountClient,
    overage: &str,
) -> Account {
    register_with_home(core, owner, client, overage, "subscription").await
}

async fn register_with_home(
    core: &Core,
    owner: &mut Client,
    client: AccountClient,
    overage: &str,
    home: &str,
) -> Account {
    let path = core.root.path().join(home);
    fs::create_dir_all(&path).unwrap();
    let response = owner
        .mutation(
            "account.register",
            json!({"client":client, "kind":"subscription", "path":path, "overage":overage}),
            Uuid::now_v7(),
        )
        .await;
    Account::from_response(&response, client)
}

async fn read(owner: &mut Client, account: &Account) {
    ok(&owner
        .req("account.read_limits", json!({"account_id":account.id}))
        .await);
}

fn claude_usage_is_supported() -> bool {
    ade_platform::host_os() != ade_platform::HostOs::Windows
}

async fn listed(owner: &mut Client, account: &Account) -> Value {
    let response = owner.req("account.list", json!({})).await;
    ok(&response)["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == account.id)
        .unwrap()
        .clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_off_in_a_fresh_personal_reading_confirms_no_extra_charges() {
    if !claude_usage_is_supported() {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    let core = core();
    let probe = claude_probe(&core, ClaudeReply::Enabled(json!(false)));
    let mut owner = core.owner().await;
    let account = register(&core, &mut owner, AccountClient::ClaudeCode, "unknown").await;
    read(&mut owner, &account).await;
    assert_eq!(probe.reads.load(Ordering::SeqCst), 1);
    let row = listed(&mut owner, &account).await;
    assert_eq!(row["overage"], "none");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_machine_answer_cannot_confirm_claude_has_no_extra_charges() {
    if !claude_usage_is_supported() {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    for reply in [
        ClaudeReply::Missing,
        ClaudeReply::Enabled(json!("false")),
        ClaudeReply::Organisation,
        ClaudeReply::Silent,
    ] {
        let core = core();
        let probe = claude_probe(&core, reply);
        let mut owner = core.owner().await;
        let account = register(&core, &mut owner, AccountClient::ClaudeCode, "unknown").await;
        read(&mut owner, &account).await;
        assert_eq!(probe.reads.load(Ordering::SeqCst), 1);
        assert_eq!(listed(&mut owner, &account).await["overage"], "unknown");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fresh_claude_off_does_not_lift_a_persons_possible() {
    if !claude_usage_is_supported() {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    let core = core();
    let probe = claude_probe(&core, ClaudeReply::Enabled(json!(false)));
    let mut owner = core.owner().await;
    let account = register(&core, &mut owner, AccountClient::ClaudeCode, "possible").await;
    read(&mut owner, &account).await;
    assert_eq!(probe.reads.load(Ordering::SeqCst), 1);
    assert_eq!(listed(&mut owner, &account).await["overage"], "possible");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_on_overrules_a_persons_no_and_silence_does_not_restore_it() {
    if !claude_usage_is_supported() {
        ade_platform::fixture_fs::left_out(
            "ADE-473: Windows has no active Claude account usage or model probe",
        );
        return;
    }
    let core = core();
    let probe = claude_probe(&core, ClaudeReply::Enabled(json!(true)));
    let mut owner = core.owner().await;
    let account = register(&core, &mut owner, AccountClient::ClaudeCode, "none").await;
    read(&mut owner, &account).await;
    assert_eq!(probe.reads.load(Ordering::SeqCst), 1);
    assert_eq!(listed(&mut owner, &account).await["overage"], "possible");
    assert_eq!(notices(&core, &account), 1);

    read(&mut owner, &account).await;
    assert_eq!(notices(&core, &account), 1);

    *probe.reply.lock().unwrap() = ClaudeReply::Silent;
    read(&mut owner, &account).await;
    assert_eq!(probe.reads.load(Ordering::SeqCst), 3);
    assert_ne!(listed(&mut owner, &account).await["overage"], "none");
}

pub(super) fn notices(core: &Core, account: &Account) -> usize {
    core.trace
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|event| {
            event.stage == Stage::Core("notifications.extra_usage_enabled")
                && event.tag == account.id
        })
        .count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_says_extra_charges_are_possible_with_credits_or_unlimited() {
    for credits in [
        json!({"hasCredits":true, "balance":"635.711103", "unlimited":false}),
        json!({"hasCredits":true, "balance":"0", "unlimited":false}),
        json!({"hasCredits":true, "balance":"unreadable", "unlimited":false}),
        json!({"hasCredits":false, "balance":"1", "unlimited":false}),
        json!({"hasCredits":false, "balance":"0", "unlimited":true}),
    ] {
        let core = core();
        let requests = codex_probe(&core, credits);
        let mut owner = core.owner().await;
        let account = register(&core, &mut owner, AccountClient::Codex, "none").await;
        read(&mut owner, &account).await;
        assert!(requests.load(Ordering::SeqCst) > 0);
        assert_eq!(listed(&mut owner, &account).await["overage"], "possible");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_balance_that_is_not_a_number_is_not_zero() {
    let core = core();
    let requests = codex_probe(
        &core,
        json!({"hasCredits":false, "balance":"unreadable", "unlimited":false}),
    );
    let mut owner = core.owner().await;
    let account = register(&core, &mut owner, AccountClient::Codex, "unknown").await;
    read(&mut owner, &account).await;
    assert!(requests.load(Ordering::SeqCst) > 0);
    assert_eq!(listed(&mut owner, &account).await["overage"], "unknown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_zero_without_a_top_up_answer_stays_unchecked() {
    let core = core();
    let requests = codex_probe(
        &core,
        json!({"hasCredits":false, "balance":"0", "unlimited":false}),
    );
    let mut owner = core.owner().await;
    let account = register(&core, &mut owner, AccountClient::Codex, "unknown").await;
    read(&mut owner, &account).await;
    assert!(requests.load(Ordering::SeqCst) > 0);
    assert_eq!(listed(&mut owner, &account).await["overage"], "unknown");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_zero_with_the_persons_no_remains_eligible_for_the_plan() {
    let core = core();
    let requests = codex_probe(
        &core,
        json!({"hasCredits":false, "balance":"0", "unlimited":false}),
    );
    let mut owner = core.owner().await;
    let project = core.project("team");
    works_on_all(&core, &project);
    let account = register(&core, &mut owner, AccountClient::Codex, "none").await;
    account.catalogue(&["gpt-6.2-sol"]);
    read(&mut owner, &account).await;
    assert!(requests.load(Ordering::SeqCst) > 0);
    assert_eq!(listed(&mut owner, &account).await["overage"], "none");
    let mut window = directory_test_picker(&core).await;
    let response = window
        .req(
            "account.plan.preview",
            json!({"project_id":project, "target":"new_agent", "client":"codex"}),
        )
        .await;
    assert_eq!(ok(&response)["next"]["account_id"], account.id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_codex_reply_without_credits_keeps_the_persons_answer_if_there_is_one() {
    for answer in ["none", "unknown"] {
        let core = core();
        let requests = codex_probe(&core, Value::Null);
        let mut owner = core.owner().await;
        let project = core.project("team");
        works_on_all(&core, &project);
        let account = register(&core, &mut owner, AccountClient::Codex, answer).await;
        account.catalogue(&["gpt-6.2-sol"]);
        read(&mut owner, &account).await;
        assert!(requests.load(Ordering::SeqCst) > 0);
        assert_eq!(listed(&mut owner, &account).await["overage"], answer);
        if answer == "none" {
            let mut window = directory_test_picker(&core).await;
            let response = window
                .req(
                    "account.plan.preview",
                    json!({"project_id":project, "target":"new_agent", "client":"codex"}),
                )
                .await;
            assert_eq!(ok(&response)["next"]["account_id"], account.id);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dismissed_codex_top_up_question_stays_dismissed_and_unchecked() {
    let mut core = core();
    let _requests = codex_probe(
        &core,
        json!({
            "hasCredits":false, "balance":"0", "unlimited":false
        }),
    );
    let mut owner = core.owner().await;
    let account = register(&core, &mut owner, AccountClient::Codex, "unknown").await;
    read(&mut owner, &account).await;
    assert_eq!(
        listed(&mut owner, &account).await["extra_charges"]["ask_codex_top_up"],
        true
    );
    let response = owner
        .req(
            "account.update",
            json!({
                "account_id":account.id, "codex_top_up":"dont_know"
            }),
        )
        .await;
    ok(&response);
    core.restart();
    let mut owner = core.owner().await;
    read(&mut owner, &account).await;
    let account = listed(&mut owner, &account).await;
    assert_eq!(account["overage"], "unknown");
    assert_ne!(account["extra_charges"]["ask_codex_top_up"], true);
    assert_eq!(account["extra_charges"]["codex_top_up"], "dont_know");
}

/// Restore a previously confirmed program answer without changing the stored quota or sign-in.
pub(super) fn store_program_no(core: &Core, account: &Account, at: i64) {
    let program = match account.client {
        AccountClient::ClaudeCode => json!({"source":"claude_usage","answer":"none","at":at}),
        AccountClient::Codex => json!({"source":"codex_credits","answer":"zero_credits","at":at}),
        _ => unreachable!(),
    };
    let handle = super::holds::store(core);
    let _held = handle.lock().unwrap();
    let changed = core
        .db()
        .execute(
            "UPDATE accounts SET overage = 'unknown', codex_top_up = ?1,
                extra_charge_evidence = json_set(COALESCE(extra_charge_evidence, '{}'),
                    '$.program', json(?2))
                WHERE id = ?3",
            params![
                (account.client == AccountClient::Codex).then_some("off"),
                program.to_string(),
                account.id
            ],
        )
        .unwrap();
    assert_eq!(changed, 1);
}
