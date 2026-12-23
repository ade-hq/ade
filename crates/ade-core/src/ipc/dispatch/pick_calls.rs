//! Pick management calls. Launch admission uses the store's pick records directly.

use std::{collections::BTreeSet, fs, sync::Mutex};

use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::{
    accounts::{billing_route, moves::BillingCheck},
    ipc::{Caller, control::grants, error, internal, not_found, object, receipts::Receipt},
    pick::{self, ActivePolicy, Inputs, Pool, Revision, Snapshot},
    store::{
        Change, Completion, OperationProgress, OperationRecord, Store, StoreError, hash_arguments,
    },
    supervisor::{Service, now, timestamp},
    wire::{
        JsonObject,
        accounts::parse_limit_timestamp,
        common::{Error, ErrorCode},
        pick::{ExceptionArgs, ExceptionRecord, HoldLiftArgs, HoldRecord, HoldSetArgs, Lifted},
        requests::Request,
        terminals::Survivors,
    },
};

type Result<T> = std::result::Result<T, Error<ErrorCode>>;
const MAX_HOLD_MS: i64 = 30 * 86_400_000;

pub(super) fn dispatch(
    service: &Service,
    handle: &Mutex<Store>,
    caller: &Caller,
    request: &Request,
    receipt: Option<&Receipt>,
) -> Result<JsonObject> {
    if let Request::PickExceptionRecord(call) = request {
        return record(service, handle, caller, required(receipt)?, &call.args);
    }
    let store = &mut *handle.lock().expect("store poisoned");
    if let Some(reply) = receipt.map(|r| r.check(store)).transpose()?.flatten() {
        return Ok(reply);
    }
    match request {
        Request::PickPolicyGet(_) => policy_get(service.platform.paths.as_ref(), store),
        Request::PickPolicyReplace(call) => replace(
            service.platform.paths.as_ref(),
            store,
            required(receipt)?,
            &call.args,
        ),
        Request::PickHoldList(call) => {
            let filter = call
                .args
                .project_id
                .as_deref()
                .map(|project| {
                    live_project(store, project)?;
                    store
                        .effective_account_plan(project)
                        .map_err(|_| internal())
                })
                .transpose()?;
            let (_, mut holds) = store.pick_holds(now()).map_err(|_| internal())?;
            if let Some(plan) = filter {
                holds.retain(|hold| {
                    plan.plan
                        .allowed
                        .iter()
                        .any(|entry| entry.account.account_id == hold.account_id)
                        || plan
                            .plan
                            .overflow
                            .iter()
                            .any(|entry| entry.account_id == hold.account_id)
                });
            }
            Ok(object(json!({"holds":holds})))
        }
        Request::PickHoldSet(call) => set(service, store, caller, required(receipt)?, &call.args),
        Request::PickHoldLift(call) => lift(store, caller, required(receipt)?, &call.args),
        Request::PickHistory(call) => {
            live_project(store, &call.args.project_id)?;
            store
                .pick_history(&call.args)
                .map(object)
                .map_err(|_| internal())
        }
        _ => Err(internal()),
    }
}

fn required(receipt: Option<&Receipt>) -> Result<&Receipt> {
    receipt.ok_or_else(internal)
}

fn live_project(store: &Store, id: &str) -> Result<crate::store::ProjectRecord> {
    store
        .project(id)
        .map_err(|_| internal())?
        .filter(|p| p.removed_at.is_none())
        .ok_or_else(|| not_found("project", id))
}

fn account_scope(
    store: &Store,
    caller: &Caller,
    op: &str,
    project: &str,
    account: &str,
) -> Result<()> {
    live_project(store, project)?;
    if matches!(caller, Caller::Owner) {
        return store
            .knows_account(account)
            .map_err(|_| internal())?
            .then_some(())
            .ok_or_else(|| not_found("account", account));
    }
    let plan = store
        .effective_account_plan(project)
        .map_err(|_| internal())?
        .plan;
    let permitted = plan
        .allowed
        .iter()
        .any(|entry| entry.account.account_id == account)
        || plan
            .overflow
            .iter()
            .any(|entry| entry.account_id == account);
    if !permitted {
        return Err(grants::denied(caller.seat(), op, "outside_scope"));
    }
    Ok(())
}

fn actor(caller: &Caller) -> Result<crate::wire::tasks::TaskActor> {
    crate::tasks::record::actor(caller)
}

fn progress(plan: Option<JsonObject>) -> OperationProgress {
    OperationProgress {
        phase: None,
        plan,
        trees: Vec::new(),
        unit_kind: None,
        survivors: Survivors::None,
    }
}

fn complete(
    receipt: &Receipt,
    store: &mut Store,
    project: &str,
    result: JsonObject,
    changes: &[Change<'_>],
) -> Result<JsonObject> {
    let mut request = receipt.request.clone();
    request.scope.project_id = Some(project.to_owned());
    Ok(Receipt { request }
        .admit_completed(
            store,
            &progress(None),
            changes,
            &Completion::Succeeded(result.clone()),
        )?
        .unwrap_or(result))
}

fn invalid(field: &str, reason: &str) -> Error<ErrorCode> {
    error(
        ErrorCode::InvalidArgument,
        "Invalid pick argument",
        false,
        json!({"pointer":format!("/args/{field}"),"reason":reason}),
    )
}

fn set(
    service: &Service,
    store: &mut Store,
    caller: &Caller,
    receipt: &Receipt,
    args: &HoldSetArgs,
) -> Result<JsonObject> {
    account_scope(
        store,
        caller,
        "pick.hold.set",
        &args.project_id,
        &args.account_id,
    )?;
    let at = now();
    let until = hold_expiry(&args.until, at)?;
    if args.why.trim().is_empty() {
        return Err(invalid("why", "required"));
    }
    let (hold_revision, holds) = store.pick_holds(at).map_err(|_| internal())?;
    let already_held_through_expiry = holds.iter().any(|hold| {
        hold.account_id == args.account_id
            && parse_limit_timestamp(&hold.until).is_some_and(|end| end >= until)
    });
    let impacted = if already_held_through_expiry {
        Vec::new()
    } else {
        last_room(service, store, &args.account_id, &holds, at)?
    };
    let confirmation = hex(&hash_arguments(&object(json!({
        "account_id":args.account_id,"until":timestamp(until),"plans":impacted,
        "hold_revision":hold_revision,
    })))
    .map_err(|_| internal())?);
    if (!impacted.is_empty() || args.confirm_impact.is_some())
        && args.confirm_impact.as_deref() != Some(&confirmation)
    {
        let visible: Vec<_> = impacted
            .iter()
            .filter(|plan| matches!(caller, Caller::Owner) || plan.project_id == args.project_id)
            .collect();
        return Err(error(
            ErrorCode::HoldLastRoom,
            "Confirm the hold's impact on subscription room",
            false,
            json!({"confirm_impact":confirmation,"plans":visible,"outside_scope_count":impacted.len()-visible.len()}),
        ));
    }
    let hold = HoldRecord {
        hold_id: Uuid::now_v7().to_string(),
        account_id: args.account_id.clone(),
        issuer: actor(caller)?,
        why: args.why.clone(),
        issued_at: timestamp(at),
        until: timestamp(until),
        lifted: None,
    };
    complete(
        receipt,
        store,
        &args.project_id,
        object(json!({"hold":hold})),
        &[Change::SetPickHold(&hold, until)],
    )
}

fn hold_expiry(value: &str, at: i64) -> Result<i64> {
    // Compare before reducing precision to milliseconds so a fractional excess cannot pass.
    let time = chrono::DateTime::parse_from_rfc3339(value)
        .map_err(|_| invalid("until", "invalid_time"))?;
    let max = chrono::DateTime::from_timestamp_millis(at + MAX_HOLD_MS).ok_or_else(internal)?;
    let until = time.timestamp_millis();
    if until <= at || time > max {
        return Err(invalid("until", "hold_expiry_range"));
    }
    Ok(until)
}

#[derive(Serialize)]
struct Impact {
    project_id: String,
    revision: i64,
    source: crate::store::account_plan::AccountPlanSource,
}

fn last_room(
    service: &Service,
    store: &Store,
    target: &str,
    holds: &[HoldRecord],
    at: i64,
) -> Result<Vec<Impact>> {
    let mut impacted = Vec::new();
    let holds: Vec<_> = holds
        .iter()
        .filter(|hold| hold.account_id != target)
        .filter_map(|hold| {
            Some(pick::Hold {
                account_id: hold.account_id.clone(),
                until: parse_limit_timestamp(&hold.until)?,
            })
        })
        .collect();
    let limits = &service.accounts.limits;
    for project in store.projects(false).map_err(|_| internal())? {
        let effective = store
            .effective_account_plan(&project.id)
            .map_err(|_| internal())?;
        let primary = &effective.plan.allowed;
        if !primary
            .iter()
            .any(|entry| entry.account.account_id == target)
        {
            continue;
        }
        let env = crate::pty::terminal_environment(service).map_err(|_| internal())?;
        let mut verified = BTreeSet::new();
        for entry in primary {
            let id = &entry.account.account_id;
            if let Some(row) = store.account(id).map_err(|_| internal())? {
                let mut env = env.clone();
                billing_route::subscription_environment(row.account.client, &mut env);
                if service.move_billing_verified(
                    &row,
                    project.canonical_path.as_path(),
                    BillingCheck {
                        env: &env,
                        codex_openai_thread: true,
                    },
                ) {
                    verified.insert(id.clone());
                }
            }
        }
        let snapshot = Snapshot::read(
            store,
            Inputs {
                project_id: project.id.clone(),
                at,
                room_percent: limits.room_percent,
                fresh_ms: limits.fresh_ms,
                profiles: Vec::new(),
                billing_verified: verified,
                holds: holds.clone(),
                capacity_blocks: Vec::new(),
                review: None,
            },
        )
        .map_err(|_| internal())?;
        if takes_last_room(&snapshot, target) {
            impacted.push(Impact {
                project_id: project.id,
                revision: effective.revision,
                source: effective.source,
            });
        }
    }
    impacted.sort_unstable_by(|a, b| a.project_id.cmp(&b.project_id));
    Ok(impacted)
}

fn takes_last_room(snapshot: &Snapshot, target: &str) -> bool {
    let mut usable = snapshot.accounts.iter().filter(|account| {
        account.pool == Pool::Primary
            && account.unavailable.is_none()
            && account.hold_until.is_none_or(|until| until <= snapshot.at)
            && account.has_subscription_room(snapshot.at, snapshot.fresh_ms, snapshot.room_percent)
    });
    usable.next().is_some_and(|account| account.id == target) && usable.next().is_none()
}

fn lift(
    store: &mut Store,
    caller: &Caller,
    receipt: &Receipt,
    args: &HoldLiftArgs,
) -> Result<JsonObject> {
    account_scope(
        store,
        caller,
        "pick.hold.lift",
        &args.project_id,
        &args.account_id,
    )?;
    let mut hold = store
        .latest_pick_hold(&args.account_id)
        .map_err(|_| internal())?
        .ok_or_else(|| not_found("hold", &args.hold_id))?;
    if hold.hold_id != args.hold_id {
        return Err(error(
            ErrorCode::Conflict,
            "Another hold replaced this hold",
            false,
            json!({"reason":"stale_hold"}),
        ));
    }
    let at = now();
    let expiry = parse_limit_timestamp(&hold.until).ok_or_else(internal)?;
    if hold.lifted.is_some() || expiry <= at {
        return complete(
            receipt,
            store,
            &args.project_id,
            object(json!({"hold":hold})),
            &[],
        );
    }
    hold.lifted = Some(Lifted {
        by: actor(caller)?,
        at: timestamp(at),
    });
    complete(
        receipt,
        store,
        &args.project_id,
        object(json!({"hold":hold})),
        &[Change::LiftPickHold(&hold, at)],
    )
}

fn record(
    service: &Service,
    handle: &Mutex<Store>,
    caller: &Caller,
    receipt: &Receipt,
    args: &ExceptionArgs,
) -> Result<JsonObject> {
    let (said_at, input) = {
        let store = handle.lock().expect("store poisoned");
        if let Some(reply) = receipt.check(&*store)? {
            return Ok(reply);
        }
        live_project(&store, &args.project_id)?;
        let said_at = parse_limit_timestamp(&args.said_at)
            .filter(|at| *at <= now())
            .ok_or_else(|| invalid("said_at", "invalid_or_future_time"))?;
        if args.owner_words.trim().is_empty() {
            return Err(invalid("owner_words", "required"));
        }
        (said_at, service.pick_tuple_input(&store, args))
    };
    let evidence = input.and_then(|input| service.read_pick_tuple(input, &args.tuple));
    let store = &mut *handle.lock().expect("store poisoned");
    if let Some(reply) = receipt.check(store)? {
        return Ok(reply);
    }
    live_project(store, &args.project_id)?;
    if !service
        .pick_tuple_is_current(store, args, evidence.map_err(|_| internal())?)
        .map_err(|_| internal())?
    {
        return Err(invalid("tuple", "unsupported_tuple"));
    }
    let start =
        Uuid::parse_str(&args.start_op_id).map_err(|_| invalid("start_op_id", "invalid_id"))?;
    if start == receipt.request.op_id
        || store
            .operation_row(start)
            .map_err(|_| internal())?
            .is_some()
        || store
            .pick_decision_for_op(start)
            .map_err(|_| internal())?
            .is_some()
    {
        return Err(error(
            ErrorCode::Conflict,
            "This start operation has already been used",
            false,
            json!({"reason":"start_op_id_used"}),
        ));
    }
    if store
        .pick_exception_exists(&args.project_id, &args.start_op_id)
        .map_err(|_| internal())?
    {
        return Err(error(
            ErrorCode::Conflict,
            "This start already has an exception",
            false,
            json!({"reason":"exception_exists"}),
        ));
    }
    let exception = ExceptionRecord {
        exception_id: Uuid::now_v7().to_string(),
        project_id: args.project_id.clone(),
        start_op_id: args.start_op_id.clone(),
        tuple: args.tuple.clone(),
        owner_words: args.owner_words.clone(),
        said_at: timestamp(said_at),
        recorder: actor(caller)?,
    };
    complete(
        receipt,
        store,
        &args.project_id,
        object(json!({"exception_id":exception.exception_id})),
        &[Change::PutPickException(&exception)],
    )
}

pub(super) fn check_raw_policy(frame: &str) -> std::result::Result<(), (String, &'static str)> {
    #[derive(Deserialize)]
    struct RawArgs<'a> {
        #[serde(borrow)]
        policy: &'a serde_json::value::RawValue,
    }
    #[derive(Deserialize)]
    struct RawCall<'a> {
        #[serde(borrow)]
        args: RawArgs<'a>,
    }
    crate::accounts::import::parse_any(frame.as_bytes())?;
    let request: RawCall<'_> =
        serde_json::from_str(frame).map_err(|_| ("/args/policy".into(), "invalid_value"))?;
    if request.args.policy.get().len() > pick::MAX_POLICY_BYTES {
        return Err(("/args/policy".into(), "too_large"));
    }
    Ok(())
}

fn policy_get(paths: &dyn ade_platform::Paths, store: &Store) -> Result<JsonObject> {
    let state = pick::for_edit(&paths.dirs().config, store).map_err(|_| policy_io())?;
    match state {
        Ok(policy) => Ok(object(
            json!({"policy":&*policy,"revision":policy.revision()}),
        )),
        Err((diagnostic, revision)) => Err(policy_error(diagnostic, Some(&revision))),
    }
}

fn revision(paths: &dyn ade_platform::Paths, store: &Store) -> Result<Revision> {
    pick::for_edit(&paths.dirs().config, store)
        .map_err(|_| policy_io())
        .map(|state| match state {
            Ok(policy) => policy.revision().clone(),
            Err((_, revision)) => revision,
        })
}

fn policy_error(diagnostic: pick::PolicyError, revision: Option<&Revision>) -> Error<ErrorCode> {
    let mut details = object(json!({"pointer":diagnostic.pointer,"reason":diagnostic.reason}));
    if let Some(revision) = revision {
        details.insert("revision".into(), json!(revision));
    }
    error(
        ErrorCode::InvalidPickPolicy,
        "The pick policy is invalid",
        false,
        json!(details),
    )
}

fn policy_io() -> Error<ErrorCode> {
    error(
        ErrorCode::OsError,
        "Could not read or publish the pick policy file",
        true,
        json!({}),
    )
}

fn stale(current: &Revision) -> Error<ErrorCode> {
    error(
        ErrorCode::Conflict,
        "The pick policy changed",
        false,
        json!({"revision":current}),
    )
}

#[derive(Serialize, Deserialize)]
struct Replacement {
    expected: Revision,
    policy: pick::Policy,
    revision: Revision,
}

fn replace(
    paths: &dyn ade_platform::Paths,
    store: &mut Store,
    receipt: &Receipt,
    args: &crate::wire::pick::ReplaceArgs,
) -> Result<JsonObject> {
    let current = revision(paths, store)?;
    if current != args.expected_revision {
        return Err(stale(&current));
    }
    let bytes = serde_json::to_vec(&args.policy).map_err(|_| internal())?;
    let policy = ActivePolicy::parse(&bytes)
        .and_then(|policy| {
            policy.resolve(store)?;
            Ok(policy)
        })
        .map_err(|problem| policy_error(problem, None))?;
    let canonical = serde_json::to_vec(&*policy).map_err(|_| internal())?;
    ActivePolicy::parse(&canonical).map_err(|problem| policy_error(problem, None))?;
    let replacement = Replacement {
        expected: current,
        policy: (*policy).clone(),
        revision: policy.revision().clone(),
    };
    let plan = progress(Some(object(&replacement)));
    if let Some(reply) = receipt.admit(store, &plan, &[])? {
        return Ok(reply);
    }
    settle_replacement(paths, store, receipt.request.op_id, &replacement).map_err(|_| internal())?
}

fn settle_replacement(
    paths: &dyn ade_platform::Paths,
    store: &mut Store,
    op: Uuid,
    replacement: &Replacement,
) -> std::result::Result<Result<JsonObject>, StoreError> {
    let mut result = apply_replacement(paths, store, replacement);
    if let Err(failure) = &mut result {
        failure.admitted = true;
    }
    let completion = match &result {
        Ok(reply) => Completion::Succeeded(reply.clone()),
        Err(failure) => Completion::Failed(serde_json::from_value(json!(failure))?),
    };
    store.update_operation(op, &progress(None), Some(&completion), now(), &[])?;
    Ok(result)
}

fn apply_replacement(
    paths: &dyn ade_platform::Paths,
    store: &Store,
    replacement: &Replacement,
) -> Result<JsonObject> {
    let current = revision(paths, store)?;
    let dir = &paths.dirs().config;
    if current != replacement.revision || !dir.join(pick::POLICY_FILE).is_file() {
        if current != replacement.expected {
            return Err(stale(&current));
        }
        paths.ensure_private_dir(dir).map_err(|_| policy_io())?;
        let staging = dir.join(format!(".pick-policy-{}.tmp", Uuid::now_v7()));
        let publish = || -> Result<()> {
            let mut file = paths
                .create_private_file(&staging)
                .map_err(|_| policy_io())?;
            serde_json::to_writer(&mut file, &replacement.policy).map_err(|_| policy_io())?;
            paths.sync_file(&file).map_err(|_| policy_io())?;
            drop(file);
            // A file edited since the initial read must keep its bytes.
            let current = revision(paths, store)?;
            if current != replacement.expected {
                return Err(stale(&current));
            }
            fs::rename(&staging, dir.join(pick::POLICY_FILE)).map_err(|_| policy_io())?;
            Ok(())
        };
        if let Err(error) = publish() {
            let _ = fs::remove_file(&staging);
            return Err(error);
        }
    }
    Ok(object(json!({"revision":replacement.revision})))
}

pub(crate) fn recover_policy(
    service: &Service,
    store: &mut Store,
    operation: OperationRecord,
) -> std::result::Result<(), StoreError> {
    let plan = operation
        .progress
        .plan
        .ok_or(StoreError::InvalidData("missing pick replacement plan"))?;
    let replacement = serde_json::from_value(serde_json::Value::Object(plan))?;
    let _ = settle_replacement(
        service.platform.paths.as_ref(),
        store,
        operation.request.op_id,
        &replacement,
    )?;
    Ok(())
}

fn hex(hash: &[u8; 32]) -> String {
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use ade_platform::fake::{self, FakeConfig};

    use super::*;
    use crate::wire::{
        accounts::{AccountLimitReading, AccountLimitWindow, LimitSource, LimitVerdict},
        common::AuthScheme,
        pick::ReplaceArgs,
    };

    #[test]
    fn qwen_exception_replays_after_its_scoped_catalogue_becomes_unavailable() {
        use crate::{
            usage::fixture::{AccountSpec, Fixture},
            wire::accounts::{
                AccountClient, AccountKind, AccountProjectEntry, AccountProjectSettings,
            },
        };

        let fixture = Fixture::new();
        let service = &fixture.service;
        fs::create_dir_all(service.platform.paths.home()).unwrap();
        let mut account = AccountSpec::new("qwen-pick", AccountClient::QwenCode, 0);
        account.kind = AccountKind::ApiKey;
        fixture.account(account);
        fixture.project("qwen-pick-project", 0, false);
        let handle = service.store_handle().unwrap();
        handle
            .lock()
            .unwrap()
            .replace_project_accounts(&AccountProjectSettings {
                project_id: "qwen-pick-project".into(),
                auto_move: false,
                limit_share_percent: None,
                allowed: vec![AccountProjectEntry {
                    account_id: "qwen-pick".into(),
                    client: Some(AccountClient::QwenCode),
                    spend_cap: None,
                }],
            })
            .unwrap();
        let (home, cwd) = fixture.with(|store| {
            (
                store.account("qwen-pick").unwrap().unwrap().canonical,
                store
                    .project("qwen-pick-project")
                    .unwrap()
                    .unwrap()
                    .canonical_path,
            )
        });
        fs::write(
            home.as_path().join("settings.json"),
            json!({
                "security": {"auth": {"selectedType": "openai"}},
                "model": {"name": "fixture-offline/qwen"},
                "modelProviders": {"openai": [{"id": "fixture-offline/qwen"}]}
            })
            .to_string(),
        )
        .unwrap();
        let args = ExceptionArgs {
            project_id: "qwen-pick-project".into(),
            start_op_id: Uuid::now_v7().to_string(),
            tuple: pick::Tuple {
                client: AccountClient::QwenCode,
                model: "fixture-offline/qwen".into(),
                effort: None,
            },
            owner_words: "Use the fixture model".into(),
            said_at: timestamp(now()),
        };
        let principal = crate::ipc::owner_principal(AuthScheme::Peer);
        let make_receipt = |op: Uuid, args: &ExceptionArgs| {
            crate::ipc::receipts::request(
                &principal,
                Uuid::now_v7().to_string(),
                "pick.exception.record",
                &op.to_string(),
                &object(args),
            )
            .unwrap()
        };
        let op = Uuid::now_v7();
        let receipt = make_receipt(op, &args);
        let submit = |receipt: &Receipt, args: &ExceptionArgs| {
            record(service, &handle, &Caller::Owner, receipt, args)
        };
        let mut with_effort = args.clone();
        with_effort.tuple.effort = Some(pick::Effort::High);
        let unsupported =
            submit(&make_receipt(Uuid::now_v7(), &with_effort), &with_effort).unwrap_err();
        assert_eq!(unsupported.code, ErrorCode::InvalidArgument);
        assert_eq!(unsupported.details["pointer"], "/args/tuple");
        let recorded = submit(&receipt, &args).unwrap();
        assert!(recorded["exception_id"].is_string());

        let input = fixture
            .with(|store| service.pick_tuple_input(store, &args))
            .unwrap();
        let proof = service.read_pick_tuple(input, &args.tuple).unwrap();
        let workspace = cwd.as_path().join(".qwen");
        fs::create_dir(&workspace).unwrap();
        fs::write(workspace.join("settings.json"), "{}").unwrap();
        assert!(
            !fixture
                .with(|store| service.pick_tuple_is_current(store, &args, proof))
                .unwrap()
        );
        assert_eq!(submit(&receipt, &args).unwrap(), recorded);

        let mut new_start = args.clone();
        new_start.start_op_id = Uuid::now_v7().to_string();
        let unsupported =
            submit(&make_receipt(Uuid::now_v7(), &new_start), &new_start).unwrap_err();
        assert_eq!(unsupported.code, ErrorCode::InvalidArgument);
        assert_eq!(unsupported.details["pointer"], "/args/tuple");
        assert_eq!(
            submit(&make_receipt(op, &new_start), &new_start)
                .unwrap_err()
                .code,
            ErrorCode::OpIdConflict
        );

        let release = ActivePolicy::release();
        let row = release
            .kinds
            .values()
            .flatten()
            .find(|row| row.client == AccountClient::Codex)
            .unwrap();
        new_start.tuple = pick::Tuple {
            client: row.client,
            model: row.model.clone(),
            effort: row.effort,
        };
        let released = submit(&make_receipt(Uuid::now_v7(), &new_start), &new_start).unwrap();
        assert!(released["exception_id"].is_string());
    }

    #[test]
    fn pick_policy_rejects_stale_replacement_and_replays_after_reopen() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(paths, &guard).unwrap();
        let old = ActivePolicy::release();
        let mut edited = (*old).clone();
        edited.owner.allow_fable = !edited.owner.allow_fable;
        let args = ReplaceArgs {
            policy: json!(edited),
            expected_revision: old.revision().clone(),
        };
        let principal = crate::ipc::owner_principal(AuthScheme::Peer);
        let request = || {
            crate::ipc::receipts::request(
                &principal,
                Uuid::now_v7().to_string(),
                "pick.policy.replace",
                &Uuid::now_v7().to_string(),
                &object(&args),
            )
            .unwrap()
        };
        let receipt = request();
        let result = replace(paths, &mut store, &receipt, &args).unwrap();
        drop(store);

        let mut store = Store::open(paths, &guard).unwrap();
        assert_eq!(receipt.check(&store).unwrap(), Some(result.clone()));
        let stale = replace(paths, &mut store, &request(), &args).unwrap_err();
        assert_eq!(stale.code, ErrorCode::Conflict);
        assert_eq!(stale.details["revision"], result["revision"]);
        assert_eq!(policy_get(paths, &store).unwrap()["policy"], args.policy);
    }

    #[test]
    fn pick_hold_checks_exact_thirty_day_boundary() {
        let at = 1_800_000_000_000;
        assert!(hold_expiry(&timestamp(at), at).is_err());
        assert_eq!(hold_expiry(&timestamp(at + 1), at).unwrap(), at + 1);
        assert_eq!(
            hold_expiry(&timestamp(at + MAX_HOLD_MS), at).unwrap(),
            at + MAX_HOLD_MS
        );
        assert!(hold_expiry(&timestamp(at + MAX_HOLD_MS + 1), at).is_err());
    }

    #[test]
    fn pick_hold_last_room_excludes_unknown_paid_and_overflow_accounts() {
        let at = 1_800_000_000_000;
        let account = |id: &str, pool, unavailable, used| pick::PlanAccount {
            id: id.into(),
            client: crate::wire::agents::AccountClient::Codex,
            pool,
            unavailable,
            ceiling: None,
            hold_until: None,
            starts: Vec::new(),
            reading: Some(AccountLimitReading {
                codex_credits: None,
                codex_reset_grants: None,
                source: LimitSource::CodexAppServer,
                verdict: LimitVerdict::Room,
                read_at: timestamp(at),
                windows: vec![AccountLimitWindow {
                    model: None,
                    name: "weekly".into(),
                    used_percent: used,
                    resets_at: None,
                    window_minutes: Some(10_080),
                    reached: false,
                }],
            }),
            gates: Vec::new(),
            history: Vec::new(),
        };
        let mut snapshot = Snapshot {
            at,
            room_percent: 90,
            fresh_ms: 300_000,
            plan_revision: 1,
            profiles: Vec::new(),
            accounts: vec![
                account("target", Pool::Primary, None, Some(20.into())),
                account("unknown", Pool::Primary, None, None),
                account("paid", Pool::Primary, Some("metered"), Some(10.into())),
                account("overflow", Pool::Overflow, None, Some(10.into())),
            ],
            capacity_blocks: Vec::new(),
            review: None,
        };
        assert!(takes_last_room(&snapshot, "target"));
        snapshot.accounts[1].reading.as_mut().unwrap().windows[0].used_percent = Some(20.into());
        assert!(!takes_last_room(&snapshot, "target"));
        snapshot.accounts[1].hold_until = Some(at + 1);
        assert!(takes_last_room(&snapshot, "target"));
    }

    #[test]
    fn pick_policy_replacement_rejects_duplicate_raw_fields() {
        assert_eq!(
            check_raw_policy(r#"{"args":{"policy":{"version":1,"version":2}}}"#)
                .unwrap_err()
                .0,
            "/args/policy/version"
        );
    }
}
