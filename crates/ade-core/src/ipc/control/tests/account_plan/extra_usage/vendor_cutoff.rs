//! A verified subscription with extra usage off can work up to the vendor's own stop.
use super::*;

fn quota(core: &Core, used: u64, enabled: Option<bool>) -> mpsc::Receiver<()> {
    let (launched, launches) = mpsc::channel();
    core.machine.register_program(
        core.root.path().canonicalize().unwrap().join("bin/claude"),
        Arc::new(move |ctx: ProcCtx, args| {
            let words: Vec<_> = args.iter().map(String::as_str).collect();
            match words.as_slice() {
                ["--version"] => ctx.write_out(b"2.1.358 (Claude Code)\n").unwrap(),
                ["auth", "status"] | ["--safe-mode", "auth", "status"] => {
                    let folder = ctx.environment().get(OsStr::new("CLAUDE_CONFIG_DIR"));
                    let status = json!({
                        "authMethod": "claude.ai", "subscriptionType": "max",
                        "configDirectory": folder.map(PathBuf::from),
                    });
                    ctx.write_out(status.to_string().as_bytes()).unwrap();
                }
                ["mcp", "serve"] => claude_answers::answer(&ctx),
                ["--safe-mode", ..] => {
                    let request = protocol_line(&ctx, &mut Vec::new()).unwrap();
                    let mut limits = claude_answers::Limits::recorded(now());
                    limits.five_hour.0 = used;
                    let (answer, kept) = match enabled {
                        Some(enabled) => recorded_claude_reply(limits, json!(enabled)),
                        None => limits.told(),
                    };
                    claude_answers::keep(&ctx, kept);
                    claude_answers::reply(&ctx, &request, answer);
                }
                _ if words.contains(&"--session-id") => {
                    launched.send(()).unwrap();
                    while matches!(
                        ctx.next_event(true, BOUND),
                        Ok(Event::Input(_) | Event::Tick | Event::Resize(_))
                    ) {}
                }
                _ => panic!("unexpected Claude command: {args:?}"),
            }
        }),
    );
    launches
}

fn generations(core: &Core) -> i64 {
    core.db()
        .query_row("SELECT COUNT(*) FROM generations", [], |row| row.get(0))
        .unwrap()
}

async fn read_at_bound(
    core: &Core,
    owner: &mut Client,
    project: &str,
    percent: u64,
    enabled: Option<bool>,
    old_answer: &str,
) -> (Account, mpsc::Receiver<()>) {
    let launches = quota(core, percent, enabled);
    let account = register(core, owner, AccountClient::ClaudeCode, old_answer).await;
    plan(core, project, &[(&account, None)], &[], true);
    read(owner, &account).await;
    let row = listed(owner, &account).await;
    assert!(
        row["limits"]["windows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|window| {
                window["name"] == "five_hour"
                    && window["used_percent"].as_f64() == Some(percent as f64)
            }),
        "{row}"
    );
    if enabled == Some(false) {
        assert_eq!(
            row["extra_charges"]["last_known"]["source"], "claude_usage",
            "{row}"
        );
        assert_eq!(
            row["extra_charges"]["last_known"]["overage"], "none",
            "{row}"
        );
        if old_answer == "possible" {
            assert_eq!(row["overage"], "possible", "{row}");
        }
    }
    (account, launches)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_starts_beyond_its_reserve_when_claude_proves_extra_usage_off() {
    if !claude_usage_is_supported() {
        return;
    }
    let core = core();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (account, launches) =
        read_at_bound(&core, &mut owner, &project, 99, Some(false), "unknown").await;
    project_threshold_at_vendor_limit(&core, &project);

    let response = start(&mut owner, &project, "worker").await;
    assert_eq!(
        response["ok"], true,
        "verified off, vendor has room: {response}"
    );
    assert_account(ok(&response), &account);
    let cards = owner
        .req("control.approval.list", json!({"project_id": project}))
        .await;
    assert_eq!(ok(&cards)["approvals"], json!([]), "{cards}");
    launches
        .recv_timeout(BOUND)
        .expect("one Claude generation started");
    assert!(launches.try_recv().is_err(), "{response}");
    assert_eq!(generations(&core), 1, "{response}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_at_ninety_nine_percent_is_refused_by_the_default_project_threshold() {
    if !claude_usage_is_supported() {
        return;
    }
    let core = core();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (account, launches) =
        read_at_bound(&core, &mut owner, &project, 99, Some(false), "unknown").await;

    let response = start(&mut owner, &project, "worker").await;
    let error = &response["error"];
    assert_eq!(error["code"], "no_account", "{response}");
    let candidates = error["details"]["candidates"].as_array().unwrap();
    assert!(
        candidates.iter().any(|row| {
            row["account_id"] == account.id
                && row["reasons"] == json!(["project_threshold_reached"])
        }),
        "{response}"
    );
    assert!(launches.try_recv().is_err(), "{response}");
    assert_eq!(generations(&core), 0, "{response}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_possible_keeps_the_reserve_when_claude_proves_extra_usage_off() {
    if !claude_usage_is_supported() {
        return;
    }
    let core = core();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (_, launches) =
        read_at_bound(&core, &mut owner, &project, 99, Some(false), "possible").await;

    let response = start(&mut owner, &project, "worker").await;
    assert_eq!(response["error"]["code"], "no_account", "{response}");
    assert!(launches.try_recv().is_err(), "{response}");
    assert_eq!(generations(&core), 0, "{response}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_past_contradiction_needs_fresh_confirmed_claude_off_to_lift_the_reserve() {
    if !claude_usage_is_supported() {
        return;
    }
    let core = core();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (account, _launches) =
        read_at_bound(&core, &mut owner, &project, 99, Some(false), "unknown").await;
    let store = core.service().store_handle().unwrap();
    let mut row = store.lock().unwrap().account(&account.id).unwrap().unwrap();
    let confirmed = row.charges.evidence.program.unwrap();
    row.charges.contradicted = true;

    assert!(row.vendor_off(confirmed.at).is_some());
    let expired_at = confirmed.at + row.charges.fresh_ms + 1;
    assert!(row.vendor_off(expired_at).is_none());
    row.charges.evidence.program = Some(confirmed.without_confirmation());
    assert!(row.vendor_off(confirmed.at).is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_persons_old_no_is_not_vendor_proof_to_start_beyond_the_reserve() {
    if !claude_usage_is_supported() {
        return;
    }
    let core = core();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (_, launches) = read_at_bound(&core, &mut owner, &project, 98, None, "none").await;

    let response = start(&mut owner, &project, "worker").await;
    assert_eq!(response["error"]["code"], "no_account", "{response}");
    assert!(launches.try_recv().is_err(), "{response}");
    assert_eq!(generations(&core), 0, "{response}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plan_still_holds_at_the_vendor_stop_with_extra_usage_off() {
    if !claude_usage_is_supported() {
        return;
    }
    let core = core();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let (_, launches) =
        read_at_bound(&core, &mut owner, &project, 100, Some(false), "unknown").await;

    let response = start(&mut owner, &project, "worker").await;
    assert_eq!(response["error"]["code"], "no_account", "{response}");
    assert!(
        response["error"]["details"]["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| {
                row["reasons"]
                    .as_array()
                    .is_some_and(|reasons| reasons.contains(&json!("vendor_limit_reached")))
            }),
        "{response}"
    );
    assert!(launches.try_recv().is_err(), "{response}");
    assert_eq!(generations(&core), 0, "{response}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_full_limit_confirmation_does_not_start_a_vendor_stopped_claude_subscription() {
    if !claude_usage_is_supported() {
        return;
    }
    let core = core();
    let mut owner = core.owner().await;
    let project = core.project("team");
    let launches = quota(&core, 100, Some(false));
    let account = register(&core, &mut owner, AccountClient::ClaudeCode, "none").await;
    read(&mut owner, &account).await;
    let row = listed(&mut owner, &account).await;
    let read_at = row["limits"]["read_at"].as_str().unwrap();

    let response = owner
        .mutation(
            "agent.start",
            json!({
                "project_id": project, "role": {"key": "worker", "title": "Worker"},
                "client": "claude_code", "account_id": account.id,
                "cwd": {"kind": "project"}, "control": {"set": "worker"},
                "confirm_full_limit": {"read_at": read_at, "confirm_extra_charge": true}
            }),
            Uuid::now_v7(),
        )
        .await;
    let details = &response["error"]["details"];
    assert_eq!(details["reason"], "vendor_limit_reached", "{response}");
    assert!(details.get("confirm_full_limit").is_none(), "{response}");
    assert!(launches.try_recv().is_err(), "{response}");
    assert_eq!(generations(&core), 0, "{response}");
}
