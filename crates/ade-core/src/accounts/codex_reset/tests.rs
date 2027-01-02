use std::{
    fs,
    path::Path,
    sync::{Arc, Mutex, Weak, mpsc},
    thread,
    time::Duration,
};

use ade_platform::fake::{Event, FakeConfig, ProcCtx, platform};
use serde_json::Value;

use super::*;
use crate::{
    accounts::new_account,
    store::Change,
    supervisor::dispatch_tests::FixtureShells,
    wire::{
        accounts::{LimitVerdict, SignInState},
        common::{AuthScheme, PrincipalKind},
    },
};

struct Vendor {
    version: &'static [u8],
    report: Value,
    outcome: Option<&'static str>,
    pause_read: Option<(mpsc::SyncSender<()>, mpsc::Receiver<()>)>,
    store: Weak<Mutex<Store>>,
    reads: usize,
    consumes: Vec<(Value, bool)>,
}

impl Vendor {
    fn new() -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self {
            version: b"codex-cli 0.180.0\n",
            report: report("usage-a", 87, Some(true), "grant-a"),
            outcome: Some("reset"),
            pause_read: None,
            store: Weak::new(),
            reads: 0,
            consumes: Vec::new(),
        }))
    }
}

fn report(usage: &str, used: u64, allowed: Option<bool>, grant: &str) -> Value {
    let mut value = json!({
        "accountId": usage,
        "rateLimits": {
            "limitId": "codex", "planType": "plus",
            "primary": {
                "usedPercent": used, "windowDurationMins": 300,
                "resetsAt": now().div_euclid(1000) + 7200
            },
            "secondary": {
                "usedPercent": used, "windowDurationMins": 10080,
                "resetsAt": now().div_euclid(1000) + 7200
            },
            "credits": { "balance": "0", "unlimited": false, "hasCredits": false }
        },
        "rateLimitResetCredits": {
            "availableCount": 1, "credits": [
                {"id": grant, "status": "available", "resetType": "codexRateLimits", "expiresAt": null}
            ]
        }
    });
    if let Some(allowed) = allowed {
        value["ordinaryUsageAllowed"] = json!(allowed);
    }
    value
}

fn serve(ctx: ProcCtx, args: &[String], vendor: &Mutex<Vendor>) {
    if args.first().is_some_and(|arg| arg == "--version") {
        let _ = ctx.write_out(vendor.lock().unwrap().version);
        ctx.exit(0);
        return;
    }
    let mut pending = Vec::new();
    while let Ok(Event::Input(bytes)) = ctx.next_event(true, Duration::from_secs(5)) {
        pending.extend(bytes);
        while let Some(newline) = pending.iter().position(|byte| *byte == b'\n') {
            let frame: Vec<_> = pending.drain(..=newline).collect();
            let message: Value = serde_json::from_slice(&frame).unwrap();
            match message["method"].as_str() {
                Some("initialize") => {
                    let _ = ctx.write_out(b"{\"id\":0,\"result\":{\"userAgent\":\"fixture\"}}\n");
                }
                Some("initialized") => {}
                Some("account/rateLimits/read") => {
                    let (result, pause) = {
                        let mut vendor = vendor.lock().unwrap();
                        vendor.reads += 1;
                        (vendor.report.clone(), vendor.pause_read.take())
                    };
                    if let Some((arrived, resume)) = pause {
                        arrived.send(()).unwrap();
                        resume.recv_timeout(Duration::from_secs(5)).unwrap();
                    }
                    if result.is_null() {
                        ctx.exit(0);
                    } else {
                        reply(&ctx, result);
                    }
                    return;
                }
                Some("account/rateLimitResetCredit/consume") => {
                    let (store, usage, outcome) = {
                        let vendor = vendor.lock().unwrap();
                        (
                            vendor.store.upgrade().unwrap(),
                            vendor.report["accountId"].as_str().unwrap().to_owned(),
                            vendor.outcome,
                        )
                    };
                    let params = message["params"].clone();
                    let admitted = store
                        .lock()
                        .unwrap()
                        .pending_codex_reset(&usage)
                        .unwrap()
                        .is_some_and(|attempt| {
                            params["creditId"].as_str() == Some(attempt.grant.id.as_str())
                                && params["idempotencyKey"] == json!(attempt.key)
                        });
                    vendor.lock().unwrap().consumes.push((params, admitted));
                    if let Some(outcome) = outcome {
                        reply(&ctx, json!({"outcome": outcome}));
                    } else {
                        ctx.exit(0);
                    }
                    return;
                }
                _ => panic!("unexpected fixture request: {message}"),
            }
        }
    }
}

fn reply(ctx: &ProcCtx, result: Value) {
    let frame = format!("{}\n", json!({"id": 1, "result": result}));
    let _ = ctx.write_out(frame.as_bytes());
}

fn open(root: &Path, vendor: &Arc<Mutex<Vendor>>) -> Service {
    let (mut platform, fake) = platform(FakeConfig::new(root)).unwrap();
    fs::create_dir_all(platform.paths.home()).unwrap();
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let program = bin.join("codex");
    fs::write(&program, "synthetic Codex executable").unwrap();
    let mut env = platform.shells.base_environment(false).unwrap().env;
    env.set("PATH", &bin);
    platform.shells = Arc::new(FixtureShells {
        delegate: platform.shells,
        git: Some((bin.join("git"), env)),
        refresh_pause: None,
    });
    let fixture = Arc::clone(vendor);
    fake.register_program(
        &program,
        Arc::new(move |ctx, args| serve(ctx, &args, &fixture)),
    );
    let guard = platform.lifetime.acquire_instance().unwrap();
    let store = Arc::new(Mutex::new(
        Store::open(platform.paths.as_ref(), &guard).unwrap(),
    ));
    vendor.lock().unwrap().store = Arc::downgrade(&store);
    let root = platform.paths.canonicalize(root).unwrap();
    let mut service = Service::new(
        platform,
        guard,
        root,
        crate::ipc::default_limits(),
        crate::pty::Manager::new(8192, 32, Duration::from_secs(1)),
    )
    .unwrap();
    service.accounts.limits.min_interval_ms = 0;
    *service.store.write().unwrap() = Some(store);
    service
}

fn account(service: &Service, root: &Path, label: &str) -> String {
    let home = root.join(label);
    fs::create_dir(&home).unwrap();
    let mut row = new_account(
        AccountClient::Codex,
        label.into(),
        AccountKind::Subscription,
        service
            .inspect_home_metadata(home.to_str().unwrap(), AccountClient::Codex, "test", false)
            .unwrap(),
        now(),
    );
    row.account.sign_in.state = SignInState::SignedIn;
    row.account.sign_in.plan = Some("plus".into());
    with_store(service, |store| {
        store.change_accounts(&[Change::PutAccount(&row)]).unwrap()
    });
    row.account.id
}

fn with_store<T>(service: &Service, f: impl FnOnce(&mut Store) -> T) -> T {
    let handle = service.store_handle().unwrap();
    f(&mut handle.lock().unwrap())
}

fn principal(kind: PrincipalKind) -> Principal {
    Principal {
        kind,
        via: match kind {
            PrincipalKind::Phone => AuthScheme::PhoneSession,
            PrincipalKind::Role | PrincipalKind::Duty => AuthScheme::RoleCapability,
            PrincipalKind::Cli => AuthScheme::CliApproval,
            _ => AuthScheme::Peer,
        },
        role_id: None,
        project_id: None,
        generation: None,
        device_id: (kind == PrincipalKind::Phone).then(|| Uuid::now_v7().to_string()),
        set: None,
        session: None,
    }
}

fn offer_description(reply: &Offer) -> String {
    match reply {
        Offer::Available(_) => "available".into(),
        Offer::Pending(_) => "pending".into(),
        Offer::Unavailable(reason) => format!("unavailable {reason:?}"),
    }
}

fn offer(service: &Service, principal: &Principal, account: &str) -> Preview {
    let reply = service.codex_reset_offer(principal, account).unwrap();
    let Offer::Available(preview) = reply else {
        panic!(
            "expected an available reset, got {}",
            offer_description(&reply)
        );
    };
    preview
}

#[test]
fn codex_reset_requires_a_person_and_admits_once() {
    let owner = principal(PrincipalKind::Owner);
    for (version, reason) in [
        (
            b"codex-cli 0.179.0\n".as_slice(),
            UnavailableReason::NotOffered,
        ),
        (b"codex-cli 0.180\n".as_slice(), UnavailableReason::NoAnswer),
    ] {
        let root = tempfile::tempdir().unwrap();
        let vendor = Vendor::new();
        vendor.lock().unwrap().version = version;
        let service = open(root.path(), &vendor);
        let account = account(&service, root.path(), "version-check");
        let reply = service.codex_reset_offer(&owner, &account).unwrap();
        assert!(
            matches!(reply, Offer::Unavailable(actual) if actual == reason),
            "version {version:?} expected {reason:?}, got {}",
            offer_description(&reply)
        );
        assert_eq!(vendor.lock().unwrap().reads, 0);
    }

    let root = tempfile::tempdir().unwrap();
    let vendor = Vendor::new();
    let service = open(root.path(), &vendor);
    let account = account(&service, root.path(), "first");
    let original = vendor.lock().unwrap().report.clone();
    let mut unsupported = original.clone();
    unsupported["rateLimits"]["planType"] = json!("team");
    let mut no_reset = original.clone();
    no_reset["rateLimitResetCredits"] = json!({"availableCount": 0});
    let mut no_summary = original.clone();
    no_summary
        .as_object_mut()
        .unwrap()
        .remove("rateLimitResetCredits");
    let mut no_details = original.clone();
    no_details["rateLimitResetCredits"] = json!({"availableCount": 1, "credits": []});
    for (answer, reason) in [
        (unsupported, UnavailableReason::NotOffered),
        (no_reset, UnavailableReason::NoReset),
        (Value::Null, UnavailableReason::NoAnswer),
        (no_summary, UnavailableReason::NoAnswer),
        (no_details, UnavailableReason::NoAnswer),
    ] {
        vendor.lock().unwrap().report = answer;
        assert!(matches!(
            service.codex_reset_offer(&owner, &account).unwrap(),
            Offer::Unavailable(actual) if actual == reason
        ));
    }
    vendor.lock().unwrap().report = original;
    let preview = offer(&service, &owner, &account);
    let operation = Uuid::now_v7();
    for kind in [PrincipalKind::Role, PrincipalKind::Cli, PrincipalKind::Duty] {
        let caller = principal(kind);
        for fault in [
            service.codex_reset_offer(&caller, &account).err(),
            service
                .confirm_codex_reset(&caller, operation, &preview)
                .err(),
            service
                .retry_codex_reset(&caller, &account, operation)
                .err(),
        ] {
            assert_eq!(fault.expect("refused").code, ErrorCode::PermissionDenied);
        }
    }
    with_store(&service, |store| {
        assert!(store.pending_codex_reset("usage-a").unwrap().is_none());
    });
    assert!(vendor.lock().unwrap().consumes.is_empty());
    let decreased = report("usage-a", 86, Some(true), "grant-a");
    let signed_in_elsewhere = report("usage-b", 87, Some(true), "grant-a");
    let replaced = report("usage-a", 87, Some(true), "other-grant");
    let mut expires = report("usage-a", 87, Some(true), "grant-a");
    expires["rateLimitResetCredits"]["credits"][0]["expiresAt"] =
        json!(now().div_euclid(1000) + 7200);
    let mut coverage = report("usage-a", 87, Some(true), "grant-a");
    coverage["rateLimits"]["planType"] = json!("pro");
    for changed in [decreased, signed_in_elsewhere, replaced, expires, coverage] {
        vendor.lock().unwrap().report = changed;
        let fault = service
            .confirm_codex_reset(&owner, operation, &preview)
            .err()
            .unwrap();
        assert_eq!(fault.code, ErrorCode::Conflict);
    }
    assert!(vendor.lock().unwrap().consumes.is_empty());

    let mut advanced = report("usage-a", 88, Some(true), "grant-a");
    advanced["rateLimits"]["primary"]["resetsAt"] = json!(
        advanced["rateLimits"]["primary"]["resetsAt"]
            .as_i64()
            .unwrap()
            + 1
    );
    vendor.lock().unwrap().report = advanced;
    let phone = principal(PrincipalKind::Phone);
    let revoked = principal(PrincipalKind::Phone);
    service
        .lan
        .fence
        .revoke(revoked.device_id.as_deref().unwrap());
    assert_eq!(
        service
            .confirm_codex_reset(&revoked, operation, &preview)
            .err()
            .unwrap()
            .code,
        ErrorCode::CapabilityRevoked,
    );
    with_store(&service, |store| {
        assert!(store.codex_reset_attempt(operation).unwrap().is_none())
    });
    thread::scope(|scope| {
        let desktop = scope.spawn(|| service.confirm_codex_reset(&owner, operation, &preview));
        let paired = scope.spawn(|| service.confirm_codex_reset(&phone, operation, &preview));
        for result in [desktop.join().unwrap(), paired.join().unwrap()] {
            let result = result.unwrap();
            assert_eq!(result.operation_id, operation);
            assert_eq!(result.outcome, Outcome::Reset);
        }
    });
    {
        let vendor = vendor.lock().unwrap();
        assert_eq!(vendor.consumes.len(), 1);
        assert!(
            vendor.consumes[0].1,
            "the receipt exists before the consume frame"
        );
    }

    // This grant deliberately exceeds the adapter's one-shot request bound.
    let long_id = "x".repeat(512);
    vendor.lock().unwrap().report = report("usage-a", 88, Some(false), &long_id);
    let preview = offer(&service, &owner, &account);
    let read_before = with_store(&service, |store| store.account(&account).unwrap().unwrap());
    let reads = vendor.lock().unwrap().reads;
    let result = service
        .confirm_codex_reset(&owner, Uuid::now_v7(), &preview)
        .unwrap();
    assert_eq!(result.outcome, Outcome::NotSent);
    assert!(result.reading.is_none());
    assert_eq!(vendor.lock().unwrap().reads, reads + 1);

    let pending = Attempt {
        operation_id: Uuid::now_v7(),
        account_id: account.clone(),
        usage_account_id: "usage-a".into(),
        grant: preview.grant,
        key: Uuid::now_v7(),
        outcome: None,
    };
    with_store(&service, |store| {
        assert!(store.admit_codex_reset(&pending).unwrap())
    });
    let result = service
        .retry_codex_reset(&owner, &account, pending.operation_id)
        .unwrap();
    assert_eq!(result.outcome, Outcome::Unconfirmed);
    assert!(result.reading.is_none());
    with_store(&service, |store| {
        let after = store.account(&account).unwrap().unwrap();
        let saved = store.pending_codex_reset("usage-a").unwrap().unwrap();
        assert_eq!(saved.key, pending.key);
        assert_eq!(after.account.limits, read_before.account.limits);
        assert_eq!(
            after.charges.evidence.program,
            read_before.charges.evidence.program
        );
    });
    let vendor = vendor.lock().unwrap();
    assert_eq!(vendor.reads, reads + 2);
    assert_eq!(vendor.consumes.len(), 1);
}

#[test]
fn codex_reset_lost_reply_replays_only_the_saved_grant_and_key() {
    let root = tempfile::tempdir().unwrap();
    let vendor = Vendor::new();
    let owner = principal(PrincipalKind::Owner);
    let operation = Uuid::now_v7();
    let service = open(root.path(), &vendor);
    let original = account(&service, root.path(), "first");
    let preview = offer(&service, &owner, &original);
    vendor.lock().unwrap().outcome = None;
    assert_eq!(
        service
            .confirm_codex_reset(&owner, operation, &preview)
            .unwrap()
            .outcome,
        Outcome::Unconfirmed,
    );
    let original_request = vendor.lock().unwrap().consumes[0].0.clone();
    drop(service);

    let service = open(root.path(), &vendor);
    let alias = account(&service, root.path(), "replacement");
    assert_eq!(vendor.lock().unwrap().consumes.len(), 1);
    vendor.lock().unwrap().report = report("usage-b", 87, Some(true), "grant-b");
    assert_eq!(offer(&service, &owner, &original).grant.id, "grant-b");
    assert_eq!(
        service
            .retry_codex_reset(&owner, &original, operation)
            .err()
            .unwrap()
            .code,
        ErrorCode::Conflict,
    );
    assert_eq!(vendor.lock().unwrap().consumes.len(), 1);

    vendor.lock().unwrap().report = report("usage-a", 87, Some(true), "grant-a");
    let phone = principal(PrincipalKind::Phone);
    service
        .lan
        .fence
        .revoke(phone.device_id.as_deref().unwrap());
    assert_eq!(
        service
            .retry_codex_reset(&phone, &alias, operation)
            .err()
            .unwrap()
            .code,
        ErrorCode::CapabilityRevoked,
    );
    let result = service
        .retry_codex_reset(&owner, &alias, operation)
        .unwrap();
    assert_eq!(result.outcome, Outcome::Unconfirmed);
    {
        let vendor = vendor.lock().unwrap();
        assert_eq!(vendor.consumes.len(), 2);
        assert_eq!(vendor.consumes[1], (original_request, true));
    }

    let capped = json!({"availableCount": 1, "credits": []});
    vendor.lock().unwrap().report["rateLimitResetCredits"] = capped;
    assert!(matches!(
        service.codex_reset_offer(&owner, &alias).unwrap(),
        Offer::Pending(id) if id == operation
    ));

    let (arrived, read_started) = mpsc::sync_channel(1);
    let (resume, proceed) = mpsc::sync_channel(1);
    {
        let mut vendor = vendor.lock().unwrap();
        vendor.report = report("usage-a", 87, Some(true), "grant-a");
        vendor.pause_read = Some((arrived, proceed));
    }
    thread::scope(|scope| {
        let retry = scope.spawn(|| service.retry_codex_reset(&owner, &alias, operation));
        read_started.recv_timeout(Duration::from_secs(5)).unwrap();
        vendor.lock().unwrap().report = report("usage-a", 87, Some(true), "next-grant");
        let next = service.codex_reset_offer(&owner, &original);
        resume.send(()).unwrap();
        assert!(matches!(next.unwrap(), Offer::Available(next) if next.grant.id == "next-grant"));
        assert_eq!(retry.join().unwrap().unwrap().outcome, Outcome::Reset);
    });
    assert_eq!(vendor.lock().unwrap().consumes.len(), 2);

    let expired = Attempt {
        operation_id: Uuid::now_v7(),
        account_id: original,
        usage_account_id: "usage-a".into(),
        grant: Grant {
            id: "historical-grant".into(),
            expires_at: Some(now().div_euclid(1000) - 60),
        },
        key: Uuid::now_v7(),
        outcome: None,
    };
    with_store(&service, |store| {
        assert!(store.admit_codex_reset(&expired).unwrap())
    });
    assert_eq!(offer(&service, &owner, &alias).grant.id, "next-grant");
    with_store(&service, |store| {
        let saved = store
            .codex_reset_attempt(expired.operation_id)
            .unwrap()
            .unwrap();
        assert_eq!(saved.outcome, Some(Outcome::Expired));
        assert_eq!(saved.key, expired.key);
    });
    assert_eq!(vendor.lock().unwrap().consumes.len(), 2);
}

#[test]
fn codex_reset_keeps_recovery_behind_fresh_reading_and_preserves_charges() {
    let root = tempfile::tempdir().unwrap();
    let vendor = Vendor::new();
    let service = open(root.path(), &vendor);
    let account = account(&service, root.path(), "first");
    let owner = principal(PrincipalKind::Owner);
    let preview = offer(&service, &owner, &account);
    vendor.lock().unwrap().report = report("usage-a", 87, Some(false), "grant-a");
    let result = service
        .confirm_codex_reset(&owner, Uuid::now_v7(), &preview)
        .unwrap();
    assert_eq!(result.outcome, Outcome::Reset);
    assert!(result.reading.unwrap().reading.unwrap().incomplete);

    let verdict = || {
        with_store(&service, |store| {
            let row = store.account(&account).unwrap().unwrap();
            let evidence = row.charges.evidence.program.expect("credit evidence");
            assert!(evidence.fresh(now(), service.accounts.limits.fresh_ms));
            service
                .accounts
                .limits
                .start_verdict(row.account.limits.as_ref(), now())
        })
    };
    assert_eq!(verdict(), LimitVerdict::Unknown);
    assert!(service.read_limits_for_start(&account).unwrap().is_none());
    assert_eq!(verdict(), LimitVerdict::Unknown);

    vendor.lock().unwrap().report = report("usage-a", 25, None, "grant-b");
    let preview = offer(&service, &owner, &account);
    let result = service
        .confirm_codex_reset(&owner, Uuid::now_v7(), &preview)
        .unwrap();
    assert!(result.reading.unwrap().reading.unwrap().incomplete);
    assert_eq!(verdict(), LimitVerdict::Unknown);
    assert!(service.read_limits_for_start(&account).unwrap().is_some());
    assert_eq!(verdict(), LimitVerdict::Room);

    vendor.lock().unwrap().report = report("usage-a", 26, Some(true), "grant-b");
    assert!(service.read_limits_for_start(&account).unwrap().is_some());
    assert_eq!(verdict(), LimitVerdict::Room);

    vendor.lock().unwrap().report = report("usage-a", 100, Some(false), "grant-b");
    service.read_limits_for_start(&account).unwrap();
    assert_eq!(verdict(), LimitVerdict::Full);
    assert_eq!(vendor.lock().unwrap().consumes.len(), 2);

    let other = self::account(&service, root.path(), "newer-evidence");
    let row = with_store(&service, |store| store.account(&other).unwrap().unwrap());
    let at = now();
    let first = service.read_codex_reset_account(&row).unwrap();
    let newer =
        service
            .accounts
            .limits
            .reading(LimitSource::CodexAppServer, first.windows, true, at);
    vendor.lock().unwrap().report = report("usage-a", 1, Some(true), "grant-b");
    let older = service.read_codex_reset_account(&row).unwrap();
    with_store(&service, |store| {
        let mut row = row;
        assert!(
            store
                .save_limit_answer(&mut row, newer.clone(), None, at, at)
                .unwrap()
        );
        let late = service
            .record_codex_limit_answer(
                store,
                row,
                LimitSource::CodexAppServer,
                (Some(older), false),
                at - 100,
                true,
            )
            .unwrap();
        assert!(
            !late.observed,
            "a charge-only write is not a new quota answer"
        );
        assert_eq!(late.result.reading.unwrap().windows, newer.windows);
        let row = store.account(&other).unwrap().unwrap();
        assert!(
            row.charges
                .evidence
                .program
                .unwrap()
                .fresh(now(), service.accounts.limits.fresh_ms)
        );
    });
}

#[test]
fn codex_reset_retry_keeps_receipt_but_discards_quota_across_payer_break() {
    for break_scope in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let vendor = Vendor::new();
        let service = open(root.path(), &vendor);
        let id = account(&service, root.path(), "reset-retry");
        let owner = principal(PrincipalKind::Owner);
        let operation = Uuid::now_v7();
        let sign_in = with_store(&service, |store| {
            let mut row = store.account(&id).unwrap().unwrap();
            row.account.sign_in.method = Some("chatgpt".into());
            store.change_accounts(&[Change::PutAccount(&row)]).unwrap();
            let pending = Attempt {
                operation_id: operation,
                account_id: id.clone(),
                usage_account_id: "usage-a".into(),
                grant: Grant {
                    id: "used-grant".into(),
                    expires_at: None,
                },
                key: Uuid::now_v7(),
                outcome: None,
            };
            assert!(store.admit_codex_reset(&pending).unwrap());
            row.account.sign_in
        });

        let (arrived, read_started) = mpsc::sync_channel(1);
        let (resume, proceed) = mpsc::sync_channel(1);
        {
            let mut vendor = vendor.lock().unwrap();
            vendor.report = report("usage-a", 25, Some(true), "next-grant");
            vendor.pause_read = Some((arrived, proceed));
        }
        let result = thread::scope(|scope| {
            let retry = scope.spawn(|| service.retry_codex_reset(&owner, &id, operation));
            read_started.recv_timeout(Duration::from_secs(5)).unwrap();
            if break_scope {
                with_store(&service, |store| {
                    let mut row = store.account(&id).unwrap().unwrap();
                    store.retire_codex_charge_scope(&mut row, now()).unwrap();
                    assert!(row.charges.codex_scope_broken());
                    assert!(
                        store
                            .save_account_sign_in(&mut row, sign_in.clone(), now())
                            .unwrap()
                    );
                    assert!(!row.charges.codex_scope_broken());
                    assert_eq!(row.account.sign_in, sign_in);
                });
            }
            resume.send(()).unwrap();
            retry.join().unwrap().unwrap()
        });

        assert_eq!(result.outcome, Outcome::Reset);
        with_store(&service, |store| {
            let attempt = store.codex_reset_attempt(operation).unwrap().unwrap();
            assert_eq!(attempt.outcome, Some(Outcome::Reset));
            let row = store.account(&id).unwrap().unwrap();
            assert_eq!(
                result.reading.is_some(),
                !break_scope,
                "a reset retry reply must not write across a payer scope break"
            );
            assert_eq!(row.account.limits.is_some(), !break_scope);
            assert_eq!(row.charges.evidence.program.is_some(), !break_scope);
        });
        let vendor = vendor.lock().unwrap();
        assert_eq!(vendor.reads, 1);
        assert!(vendor.consumes.is_empty());
    }
}
