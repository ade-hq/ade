use ade_platform::fake::{FakeConfig, FakeHandle, platform};
use tempfile::TempDir;

use super::*;
use crate::{
    agents::qwen::Effect,
    homes::{
        StdFs,
        hashing::sha256_hex,
        layer::{
            LayerPaths,
            state::{LayerState, LineState, StateStore},
        },
    },
    ipc::{default_limits, receipts},
    store::{ProjectRecord, TerminalRecord},
    wire::{
        accounts::{
            GeneratorGetArgs, GeneratorLayerAction, GeneratorLayerArgs, GeneratorPreviewArgs,
            ProbeHomeArgs, SignInSource,
        },
        common::{AuthScheme, Size},
        projects::{ProjectOrigin, ProjectState},
        terminals::{PastQuery, PastSessions, Shell, State},
    },
};

fn open(root: &Path) -> Service {
    open_fixture(root).0
}

fn open_fixture(root: &Path) -> (Service, FakeHandle) {
    let (platform, fake) = platform(FakeConfig::new(root)).unwrap();
    let guard = platform.lifetime.acquire_instance().unwrap();
    let store = Store::open(platform.paths.as_ref(), &guard).unwrap();
    let root = platform.paths.canonicalize(root).unwrap();
    let service = Service::new(
        platform,
        guard,
        root,
        default_limits(),
        crate::pty::Manager::new(8192, 32, Duration::from_secs(1)),
    )
    .unwrap();
    *service.store.write().unwrap() = Some(Arc::new(Mutex::new(store)));
    (service, fake)
}

fn owner() -> Principal {
    serde_json::from_value(json!({"kind": PrincipalKind::Owner, "via": AuthScheme::Peer})).unwrap()
}

fn request(op: &str, args: JsonObject) -> Receipt {
    receipts::request(
        &owner(),
        "synthetic-core".into(),
        op,
        &Uuid::now_v7().to_string(),
        &args,
    )
    .unwrap()
}

fn confirm(id: &str) -> Receipt {
    request(
        "account.profile.confirm",
        object(json!({"review_id": id, "accept_new_registration": true})),
    )
}

fn record(service: &Service, client: AccountClient, home: &Path) -> AccountRecord {
    fs::create_dir_all(home).unwrap();
    new_account(
        client,
        "Synthetic".into(),
        AccountKind::Subscription,
        service
            .inspect_home_metadata(home.to_str().unwrap(), client, "test", false)
            .unwrap(),
        now(),
    )
}

fn store_row(service: &Service, row: &AccountRecord) {
    service
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .apply(&[Change::PutAccount(row)])
        .unwrap();
}

fn different_id() -> FileId {
    // The Windows fake uses a canonical path as its identity. Seed an older
    // identity explicitly so the same fixture works on all hosted systems.
    serde_json::from_value(json!("previous-synthetic-directory-identity")).unwrap()
}

fn changed(service: &Service) -> AccountRecord {
    let mut row = record(
        service,
        AccountClient::Codex,
        &service
            .platform
            .paths
            .home()
            .join(AccountClient::Codex.plain_home()),
    );
    row.account.is_default = true;
    row.account.sign_in.state = SignInState::SignedIn;
    row.account.overage = AccountOverage::Possible;
    row.account.projection = Projection::Ade;
    row.file_id = different_id();
    row.charges.reconcile(
        &mut row.account,
        now(),
        crate::accounts::extra_usage::DEFAULT_FRESH_MS,
    );
    store_row(service, &row);
    row
}

fn review(service: &Service, row: &AccountRecord) -> String {
    service.profile_review(&row.account.id).unwrap()["review_id"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn single_account_and_durable_replay_keep_the_historical_default() {
    let temp = tempfile::tempdir().unwrap();
    let service = open(temp.path());
    let old = changed(&service);
    let db = service.store_handle().unwrap();
    let review = service.profile_review(&old.account.id).unwrap();
    let id = review["review_id"].as_str().unwrap();
    assert_eq!(review["was_default"], true);
    assert!(
        db.lock()
            .unwrap()
            .account(&old.account.id)
            .unwrap()
            .is_some_and(|row| {
                !row.profile_retired
                    && row.account == old.account
                    && row.updated_at == old.updated_at
            })
    );
    assert_eq!(db.lock().unwrap().accounts().unwrap().len(), 1);
    let receipt = confirm(id);
    let mut non_peer = confirm(id);
    non_peer.request.principal.via = AuthScheme::LoopbackToken;
    assert_eq!(
        service
            .profile_confirm(&non_peer, id, true)
            .unwrap_err()
            .code,
        ErrorCode::PermissionDenied
    );
    let result = service.profile_confirm(&receipt, id, true).unwrap();
    let new_id = result["new_account_id"].as_str().unwrap();
    assert_ne!(new_id, old.account.id);
    assert_eq!(result["account_id"], old.account.id);
    {
        let mut store = db.lock().unwrap();
        let previous = store.account(&old.account.id).unwrap().unwrap();
        assert!(previous.profile_retired);
        assert!(previous.account.is_default);
        assert_eq!(previous.account.sign_in, old.account.sign_in);
        let fresh = store.account(new_id).unwrap().unwrap();
        assert!(!fresh.account.is_default);
        assert_eq!(
            fresh.account.sign_in,
            crate::wire::accounts::AccountSignIn::default()
        );
        assert_eq!(fresh.account.home.origin, HomeOrigin::Adopted);
        assert_eq!(fresh.account.projection, Projection::None);
        assert_eq!(fresh.account.overage, AccountOverage::Unknown);
        assert_eq!(fresh.account.limits, None);
        let implicit = ResolveArgs {
            client: AccountClient::Codex,
            account_id: None,
            role_id: None,
            project_id: None,
        };
        assert_eq!(select(&store, &implicit).unwrap().0, old.account.id);

        // Even a stale pre-retirement snapshot cannot restore the old row.
        store.apply(&[Change::PutAccount(&old)]).unwrap();
        assert!(
            store
                .account(&old.account.id)
                .unwrap()
                .unwrap()
                .profile_retired
        );
    }
    assert_eq!(service.profile_confirm(&receipt, id, true).unwrap(), result);
    assert!(service.profile_confirm(&confirm(id), id, true).is_err());
    drop(db);
    drop(service);
    let restarted = open(temp.path());
    assert_eq!(
        restarted.profile_confirm(&receipt, id, true).unwrap(),
        result
    );
    assert!(restarted.profile_confirm(&confirm(id), id, true).is_err());
}

#[test]
fn cancellation_expiry_new_review_and_receipt_scope() {
    let temp = tempfile::tempdir().unwrap();
    let service = open(temp.path());
    let old = changed(&service);
    let first = review(&service, &old);
    let second = review(&service, &old);
    assert_eq!(service.profile_cancel(&first).unwrap()["cancelled"], false);
    assert!(
        service
            .profile_confirm(&confirm(&second), &first, true)
            .is_err()
    );
    assert_eq!(service.profile_cancel(&second).unwrap()["cancelled"], true);
    assert!(
        service
            .profile_confirm(&confirm(&second), &second, true)
            .is_err()
    );

    let expired = review(&service, &old);
    service
        .accounts
        .profile_reviews
        .0
        .lock()
        .unwrap()
        .as_mut()
        .unwrap()
        .started -= REVIEW_LIFETIME;
    assert!(
        service
            .profile_confirm(&confirm(&expired), &expired, true)
            .is_err()
    );
    let store = service.store_handle().unwrap();
    assert_eq!(
        store.lock().unwrap().registered_accounts().unwrap().len(),
        1
    );
}

#[test]
fn changed_snapshot_and_colliding_registration_do_not_admit() {
    let temp = tempfile::tempdir().unwrap();
    let service = open(temp.path());
    let mut row = changed(&service);
    let id = review(&service, &row);
    assert!(
        service
            .check_sign_in(&row.account.id, Some(&owner()))
            .is_err()
    );
    row.account.label = "Edited label".into();
    store_row(&service, &row);
    assert!(service.profile_confirm(&confirm(&id), &id, true).is_err());

    let id = review(&service, &row);
    let mut other = record(
        &service,
        AccountClient::ClaudeCode,
        Path::new(&row.account.home.path),
    );
    other.account.home.location = HomeLocation::Elsewhere;
    store_row(&service, &other);
    assert!(service.profile_confirm(&confirm(&id), &id, true).is_err());
    assert!(service.profile_review(&row.account.id).is_err());
    assert!(service.profile_review(&other.account.id).is_err());
}

#[test]
fn a_second_directory_change_invalidates_the_review_and_the_original_stays_retired() {
    let temp = tempfile::tempdir().unwrap();
    let (service, fake) = open_fixture(temp.path());
    let home = temp.path().join("registered-home");
    let row = record(&service, AccountClient::Codex, &home);
    store_row(&service, &row);
    assert!(service.profile_review(&row.account.id).is_err());
    let original = temp.path().join("original-directory");
    fs::rename(&home, &original).unwrap();
    assert!(service.profile_review(&row.account.id).is_err());
    fs::create_dir(&home).unwrap();
    let paths = service.platform.paths.as_ref();
    // Some fakes derive identity from the path. Supply distinct identities for
    // the two real replacement directories only when their native fake IDs coincide.
    let reports_same_id = paths.file_id(&home).unwrap() == row.file_id;
    let replacement_id = |name| {
        if reports_same_id {
            fake.set_faults(|faults| {
                let id = serde_json::from_value(json!(name)).unwrap();
                faults.paths.file_id_override = Some((row.canonical.as_path().to_owned(), id));
            });
        }
        paths.file_id(&home).unwrap()
    };
    let first_file_id = replacement_id("synthetic-first-replacement");
    assert_ne!(first_file_id, row.file_id);
    let first = review(&service, &row);
    fs::rename(&home, temp.path().join("first-replacement")).unwrap();
    fs::create_dir(&home).unwrap();
    assert_ne!(
        replacement_id("synthetic-second-replacement"),
        first_file_id
    );
    assert!(
        service
            .profile_confirm(&confirm(&first), &first, true)
            .is_err()
    );

    let second = review(&service, &row);
    service
        .profile_confirm(&confirm(&second), &second, true)
        .unwrap();
    fs::rename(&home, temp.path().join("confirmed-directory")).unwrap();
    fs::rename(original, &home).unwrap();
    fake.set_faults(|faults| faults.paths.file_id_override = None);
    assert_eq!(paths.file_id(&home).unwrap(), row.file_id);
    let db = service.store_handle().unwrap();
    let retired = db
        .lock()
        .unwrap()
        .account(&row.account.id)
        .unwrap()
        .unwrap();
    assert!(retired.profile_retired);
    assert!(service.require_account_home(&retired).is_err());
    assert!(
        service
            .check_sign_in(&row.account.id, Some(&owner()))
            .is_err()
    );
}

#[test]
fn generator_routes_refuse_a_retired_registration_after_its_original_directory_returns() {
    let temp = tempfile::tempdir().unwrap();
    let (service, fake) = open_fixture(temp.path());
    let paths = service.platform.paths.as_ref();
    let home = paths.home().join(AccountClient::Codex.plain_home());
    let mut row = record(&service, AccountClient::Codex, &home);
    row.account.projection = Projection::External;
    store_row(&service, &row);
    let db = service.store_handle().unwrap();
    let rules = home.join("AGENTS.md");
    let rules_bytes = b"Original synthetic rules\n";
    fs::write(&rules, rules_bytes).unwrap();

    let source = temp.path().join("rulesync-source");
    fs::create_dir_all(source.join(".rulesync")).unwrap();
    let source = paths.canonicalize(&source).unwrap();
    let base = source.as_path().join("rulesync.jsonc");
    let base_bytes = br#"{"targets":["codexcli"],"features":["rules"]}"#;
    fs::write(&base, base_bytes).unwrap();
    let get = GeneratorGetArgs {
        account_id: row.account.id.clone(),
        source: Some(source.as_str().into()),
    };
    let live = service.generator_options(&db, &get).unwrap();
    assert_eq!(live.sources, [source.as_str()]);
    let plan = live.layer.unwrap();
    let local = Path::new(&plan.destination);
    assert_eq!(local.parent(), Some(source.as_path()));
    fs::write(local, &plan.content).unwrap();

    let layer_paths = LayerPaths::new(paths);
    let layer_item = layer_paths.layer.join("synthetic-layer-item");
    let layer_bytes = b"Synthetic layer contents\n";
    fs::create_dir_all(&layer_paths.layer).unwrap();
    fs::write(&layer_item, layer_bytes).unwrap();
    let layer_fs = StdFs::new(Arc::clone(&service.platform.paths));
    let state_store = StateStore {
        paths,
        fs: &layer_fs,
    };
    let active = LayerState {
        state: LineState::Written,
        local_file: Some(local.to_owned()),
        local_hash: Some(sha256_hex(plan.content.as_bytes())),
        revision: Some("synthetic-revision".into()),
        layer_hash: Some("synthetic-layer-hash".into()),
    };
    state_store.write(&active).unwrap();
    let state_bytes = fs::read(&layer_paths.state).unwrap();
    assert!(service.generator_options(&db, &get).unwrap().layer_on);

    let original = temp.path().join("original-generator-home");
    fs::rename(&home, &original).unwrap();
    fs::create_dir(&home).unwrap();
    if paths.file_id(&home).unwrap() == row.file_id {
        fake.set_faults(|faults| {
            faults.paths.file_id_override =
                Some((row.canonical.as_path().to_owned(), different_id()));
        });
    }
    assert_ne!(paths.file_id(&home).unwrap(), row.file_id);
    let changed = service.generator_options(&db, &get).err().unwrap();
    assert_eq!(changed.code, ErrorCode::Conflict);
    assert_eq!(changed.details["state"], "generator_changed");
    let review_id = review(&service, &row);
    let confirmed = service
        .profile_confirm(&confirm(&review_id), &review_id, true)
        .unwrap();
    fs::rename(&home, temp.path().join("confirmed-generator-home")).unwrap();
    fs::rename(&original, &home).unwrap();
    fake.set_faults(|faults| faults.paths.file_id_override = None);
    {
        let store = db.lock().unwrap();
        let retired = store.account(&row.account.id).unwrap().unwrap();
        assert!(retired.profile_retired);
        assert_eq!(retired.canonical, paths.canonicalize(&home).unwrap());
        assert_eq!(retired.file_id, paths.file_id(&home).unwrap());
    }

    let preview = GeneratorPreviewArgs {
        account_id: row.account.id.clone(),
        source: source.as_str().into(),
    };
    let add = GeneratorLayerArgs {
        account_id: row.account.id.clone(),
        source: source.as_str().into(),
        action: GeneratorLayerAction::Add,
        destination: Some(plan.destination.clone()),
        content: Some(plan.content.clone()),
    };
    let disable = GeneratorLayerArgs {
        action: GeneratorLayerAction::Disable,
        destination: None,
        content: None,
        ..add.clone()
    };
    let principal = owner();
    for (operation, result) in [
        ("get", service.generator_options(&db, &get).map(|_| ())),
        (
            "preview",
            service.generator_preview(&db, &preview).map(|_| ()),
        ),
        (
            "layer add",
            service.generator_layer(&db, &principal, &add).map(|_| ()),
        ),
        (
            "layer disable",
            service
                .generator_layer(&db, &principal, &disable)
                .map(|_| ()),
        ),
    ] {
        let failure = result.expect_err(operation);
        assert_eq!(failure.code, ErrorCode::AccountUnusable, "{operation}");
        assert_eq!(failure.details["account_id"], row.account.id, "{operation}");
        assert_eq!(failure.details["reason"], "home_missing", "{operation}");
        assert!(!failure.admitted, "{operation}");
    }
    assert_eq!(fs::read(&rules).unwrap(), rules_bytes);
    assert_eq!(fs::read(&base).unwrap(), base_bytes);
    assert_eq!(fs::read(local).unwrap(), plan.content.as_bytes());
    assert_eq!(fs::read(&layer_item).unwrap(), layer_bytes);
    assert_eq!(fs::read(&layer_paths.state).unwrap(), state_bytes);
    assert_eq!(state_store.read().unwrap(), active);
    assert!(!layer_paths.next.exists());
    let store = db.lock().unwrap();
    assert!(
        store
            .account(&row.account.id)
            .unwrap()
            .unwrap()
            .profile_retired
    );
    let live = store.accounts().unwrap();
    assert_eq!(live.len(), 1);
    assert_eq!(confirmed["new_account_id"], live[0].account.id);
}

#[test]
fn concurrent_confirmations_commit_one_registration() {
    let temp = tempfile::tempdir().unwrap();
    let service = open(temp.path());
    let row = changed(&service);
    let id = review(&service, &row);
    let first = confirm(&id);
    let second = confirm(&id);
    std::thread::scope(|scope| {
        let background = scope.spawn(|| service.profile_confirm(&first, &id, true));
        let result = service.profile_confirm(&second, &id, true);
        assert_ne!(background.join().unwrap().is_ok(), result.is_ok());
    });
    let db = service.store_handle().unwrap();
    let store = db.lock().unwrap();
    assert_eq!(store.accounts().unwrap().len(), 1);
    assert!(
        store
            .account(&row.account.id)
            .unwrap()
            .unwrap()
            .profile_retired
    );
}

#[test]
fn no_receipt_or_retirement_survives_a_failed_transaction() {
    let temp = tempfile::tempdir().unwrap();
    let service = open(temp.path());
    let mut old = changed(&service);
    let id = review(&service, &old);
    let receipt = confirm(&id);
    let db = service.store_handle().unwrap();
    let mut store = db.lock().unwrap();
    let mut duplicate = record(
        &service,
        AccountClient::Codex,
        Path::new(&old.account.home.path),
    );
    old.profile_retired = true;
    // The equivalent of an insert failing after the retirement has been written.
    duplicate.account.is_default = true;
    assert!(
        receipt
            .admit_completed(
                &mut store,
                &progress(),
                &[Change::PutAccount(&old), Change::PutAccount(&duplicate)],
                &Completion::Succeeded(object(json!({}))),
            )
            .is_err()
    );
    assert!(receipt.check(&*store).unwrap().is_none());
    assert!(
        !store
            .account(&old.account.id)
            .unwrap()
            .unwrap()
            .profile_retired
    );
    drop(store);
    assert!(service.profile_confirm(&receipt, &id, true).is_ok());
}

#[test]
fn removal_and_registration_preserve_the_retirement_tombstone() {
    let temp = tempfile::tempdir().unwrap();
    let (service, fake) = open_fixture(temp.path());
    let old = changed(&service);
    let probe = ProbeHomeArgs {
        client: AccountClient::Codex,
        path: old.account.home.path.clone(),
    };
    assert_eq!(
        service.probe_home(&probe).unwrap_err().code,
        ErrorCode::AccountUnusable
    );
    let id = review(&service, &old);
    let result = service.profile_confirm(&confirm(&id), &id, true).unwrap();
    let new_id = result["new_account_id"].as_str().unwrap();
    for account_id in [old.account.id.as_str(), new_id] {
        service
            .remove_account(
                &request("account.remove", object(json!({"account_id": account_id}))),
                account_id,
            )
            .unwrap();
    }
    let store = service.store_handle().unwrap();
    let store = store.lock().unwrap();
    let home = service
        .inspect_home_metadata(&old.account.home.path, AccountClient::Codex, "test", false)
        .unwrap();
    assert!(
        store
            .removed_account(AccountClient::Codex, &home.canonical, &home.file_id)
            .unwrap()
            .is_none()
    );
    assert!(
        store
            .import_removed_home(home.canonical.as_str(), home.file_id.as_str())
            .unwrap()
    );
    assert!(
        store
            .history_accounts()
            .unwrap()
            .into_iter()
            .any(|row| row.account.id == old.account.id && row.profile_retired)
    );
    drop(store);

    let project = project(&service, &temp);
    let old_session = Uuid::now_v7();
    let plain_session = Uuid::now_v7().to_string();
    ended_codex_launch(
        &service,
        &project,
        &json!({"client": "codex", "account_id": old.account.id, "session_id": old_session}),
    );
    let sessions = Path::new(&probe.path).join("sessions");
    fs::create_dir(&sessions).unwrap();
    for session in [old_session.to_string(), plain_session.clone()] {
        let meta = json!({"type": "session_meta", "payload": {
            "id": session, "cwd": project.canonical_path.as_str()
        }});
        fs::write(
            sessions.join(format!("rollout-{session}.jsonl")),
            format!("{meta}\n"),
        )
        .unwrap();
    }
    let list = || {
        let past = crate::pty::lifecycle::past_sessions(
            &service,
            &service.store_handle().unwrap(),
            &owner(),
            Some(&project.id),
            &PastQuery {
                client: AccountClient::Codex,
                role_key: None,
            },
        )
        .unwrap();
        for session in [old_session.to_string(), plain_session.clone()] {
            eprintln!("history stages for a canonical launch transcript");
            service.report_past_history_stages(
                &project,
                AccountClient::Codex,
                Path::new(&probe.path),
                &sessions.join(format!("rollout-{session}.jsonl")),
                &session,
                &past,
            );
        }
        past
    };
    let args = json!({"client": "codex", "path": old.account.home.path, "kind": "subscription"});
    fake.set_faults(|faults| {
        faults.paths.file_id_override =
            Some((old.canonical.as_path().to_owned(), old.file_id.clone()));
    });
    assert_eq!(
        service.probe_home(&probe).unwrap_err().details["reason"],
        "home_changed"
    );
    assert!(list().sessions.is_empty());
    let retired_attempt = request("account.register", object(&args));
    let failure = service
        .register_account(
            &retired_attempt,
            &serde_json::from_value(args.clone()).unwrap(),
        )
        .unwrap_err();
    assert_eq!(failure.details["state"], "profile_retired");

    fake.set_faults(|faults| faults.paths.file_id_override = None);
    service.probe_home(&probe).unwrap();
    let plain = list();
    assert_history_checkout_controls(&service, &project, AccountClient::Codex, &plain);
    assert_eq!(plain.sessions.len(), 1);
    assert_eq!(plain.sessions[0].session_id, plain_session);
    assert_eq!(plain.sessions[0].account_id, None);

    let receipt = request("account.register", object(&args));
    let result = service
        .register_account(&receipt, &serde_json::from_value(args).unwrap())
        .unwrap();
    assert_eq!(result["outcome"], "registered");
    assert_ne!(result["account"]["id"], old.account.id);
    assert_ne!(result["account"]["id"], new_id);
    let registered = list();
    assert_eq!(registered.sessions.len(), 1);
    assert_eq!(registered.sessions[0].session_id, plain_session);
    assert_eq!(
        registered.sessions[0].account_id.as_deref(),
        result["account"]["id"].as_str()
    );
}

fn project(service: &Service, temp: &TempDir) -> ProjectRecord {
    let path = temp.path().join("project");
    fs::create_dir(&path).unwrap();
    let paths = &service.platform.paths;
    let canonical = paths.canonicalize(&path).unwrap();
    let id = paths.file_id(&path).unwrap();
    let row = ProjectRecord {
        id: Uuid::now_v7().to_string(),
        key: "synthetic".into(),
        name: "Synthetic project".into(),
        path: path.to_str().unwrap().into(),
        canonical_path: canonical.clone(),
        file_id: id.clone(),
        common_dir: canonical,
        common_dir_file_id: id,
        default_branch: Some("main".into()),
        state: ProjectState::Ok,
        origin: ProjectOrigin::Local,
        added_at: now(),
        updated_at: now(),
        removed_at: None,
    };
    service
        .store_handle()
        .unwrap()
        .lock()
        .unwrap()
        .apply(&[Change::PutProject(&row)])
        .unwrap();
    row
}

fn assert_history_checkout_controls(
    service: &Service,
    project: &ProjectRecord,
    client: AccountClient,
    listed: &PastSessions,
) {
    Service::assert_past_checkout_controls(client, project);

    let parent = project
        .canonical_path
        .as_path()
        .parent()
        .expect("fixture checkout has a parent");
    let control = tempfile::tempdir_in(parent)
        .unwrap_or_else(|_| panic!("raw checkout control directory is available"));
    let id = Uuid::now_v7().to_string();
    let (transcript, record) = match client {
        AccountClient::Codex => (
            control
                .path()
                .join("sessions")
                .join(format!("rollout-{id}.jsonl")),
            json!({"type": "session_meta", "payload": {"id": id, "cwd": project.path}}),
        ),
        AccountClient::QwenCode => (
            control
                .path()
                .join("projects")
                .join("control")
                .join("chats")
                .join(format!("{id}.jsonl")),
            json!({"type": "user", "sessionId": id, "cwd": project.path,
                "message": {"parts": [{"text": "Raw checkout control"}]}}),
        ),
        _ => unreachable!("fixture client has a raw checkout control layout"),
    };
    let folder = transcript
        .parent()
        .expect("raw control transcript has a parent");
    assert!(fs::create_dir_all(folder).is_ok());
    assert!(fs::write(&transcript, format!("{record}\n")).is_ok());
    // The control stays outside the history roots used by the saved list.
    eprintln!("history stages for an isolated raw checkout control");
    service.report_past_history_stages(project, client, control.path(), &transcript, &id, listed);
}

fn ended_codex_launch(service: &Service, project: &ProjectRecord, launch: &serde_json::Value) {
    let terminal = Uuid::now_v7().to_string();
    let cwd = project.canonical_path.as_str();
    let connection =
        rusqlite::Connection::open(service.platform.paths.dirs().state.join("ade.sqlite3"))
            .unwrap();
    connection
        .execute(
            "INSERT INTO terminals (id, cwd, cwd_canonical, shell_program, shell_args,
                env_names, cols, rows, state, generation, position, created_at, updated_at)
             VALUES (?1, ?2, ?2, 'synthetic-shell', '[]', '[]', 80, 24, 'exited', 1, 0, ?3, ?3)",
            rusqlite::params![terminal, cwd, now()],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO generations (terminal_id, n, state, boot, unit_kind, cwd_canonical,
                core_instance, started_at, ended_at, launch)
             VALUES (?1, 1, 'ended', 'synthetic-boot', 'unknown', ?2, 'synthetic-core', ?3, ?3, ?4)",
            rusqlite::params![terminal, cwd, now(), launch.to_string()],
        )
        .unwrap();
}

#[test]
fn review_rechecks_saved_and_imported_accounts_after_a_client_handover() {
    let temp = tempfile::tempdir().unwrap();
    let service = open(temp.path());
    let old = changed(&service);
    let other = record(&service, AccountClient::Codex, &temp.path().join("other"));
    store_row(&service, &other);
    let project = project(&service, &temp);
    let role = |key: &str| -> crate::wire::agents::AdapterRole {
        serde_json::from_value(json!({
            "id": Uuid::now_v7(), "project_id": project.id, "key": key, "title": key,
            "client": "claude_code", "history": [], "state": "never_started",
            "created_at": timestamp(now()), "updated_at": timestamp(now()),
        }))
        .unwrap()
    };
    let saved = role("saved");
    let imported = role("imported");
    let unbound = role("unbound");
    let mut binding = AccountBinding {
        client: AccountClient::Codex,
        account_id: old.account.id.clone(),
        resolved_by: ResolvedBy::Explicit,
    };
    let db = service.store_handle().unwrap();
    db.lock()
        .unwrap()
        .apply(&[
            Change::PutRole(&saved, now()),
            Change::PutRole(&imported, now()),
            Change::PutRole(&unbound, now()),
            Change::PutRoleAccount {
                role: &saved.id,
                binding: &binding,
            },
        ])
        .unwrap();
    let connection =
        rusqlite::Connection::open(service.platform.paths.dirs().state.join("ade.sqlite3"))
            .unwrap();
    connection
        .execute(
            "INSERT INTO account_import_roles (role_id, client, account_id, session_id, read_paths)
             VALUES (?1, 'codex', ?2, ?3, '[]')",
            rusqlite::params![imported.id, old.account.id, Uuid::now_v7().to_string()],
        )
        .unwrap();

    let preview = service.profile_review(&old.account.id).unwrap();
    assert_eq!(
        preview["roles"]
            .as_array()
            .unwrap()
            .iter()
            .map(|role| role["id"].as_str().unwrap())
            .collect::<std::collections::BTreeSet<_>>(),
        std::collections::BTreeSet::from([saved.id.as_str(), imported.id.as_str()])
    );
    binding.account_id = other.account.id;
    db.lock()
        .unwrap()
        .apply(&[Change::PutRoleAccount {
            role: &saved.id,
            binding: &binding,
        }])
        .unwrap();
    let review_id = preview["review_id"].as_str().unwrap();
    assert_eq!(
        service
            .profile_confirm(&confirm(review_id), review_id, true)
            .unwrap_err()
            .details["state"],
        "profile_review_stale"
    );

    let review_id = review(&service, &old);
    connection
        .execute(
            "UPDATE account_import_roles SET session_id = ?2 WHERE role_id = ?1",
            rusqlite::params![imported.id, Uuid::now_v7().to_string()],
        )
        .unwrap();
    assert_eq!(
        service
            .profile_confirm(&confirm(&review_id), &review_id, true)
            .unwrap_err()
            .details["state"],
        "profile_review_stale"
    );
}

#[test]
fn past_sessions_skip_the_changed_default_and_keep_running_bindings() {
    let temp = tempfile::tempdir().unwrap();
    let service = open(temp.path());
    let mut old = changed(&service);
    let project = project(&service, &temp);
    let terminal = TerminalRecord {
        id: Uuid::now_v7().to_string(),
        project_id: Some(project.id.clone()),
        worktree_id: None,
        cwd: project.path.clone(),
        cwd_canonical: project.canonical_path.clone(),
        shell: Shell {
            program: "synthetic-shell".into(),
            args: vec![],
        },
        env_names: vec![],
        title_user: None,
        size: Size { cols: 80, rows: 24 },
        state: State::Running,
        generation: 1,
        position: 0,
        created_at: now(),
        updated_at: now(),
        closed_at: None,
    };
    let binding = AccountBinding {
        client: AccountClient::Codex,
        account_id: old.account.id.clone(),
        resolved_by: ResolvedBy::ClientDefault,
    };
    let role: crate::wire::agents::AdapterRole = serde_json::from_value(json!({
        "id": Uuid::now_v7(), "project_id": project.id, "key": "worker", "title": "Synthetic role",
        "client": "codex", "history": [], "state": "never_started",
        "created_at": timestamp(now()), "updated_at": timestamp(now()),
    }))
    .unwrap();
    let db = service.store_handle().unwrap();
    let settings = AccountProjectSettings {
        project_id: project.id.clone(),
        auto_move: false,
        limit_share_percent: None,
        allowed: vec![
            serde_json::from_value(json!({"account_id": old.account.id, "client": "codex"}))
                .unwrap(),
        ],
    };
    {
        let mut store = db.lock().unwrap();
        store
            .apply(&[
                Change::PutTerminal(&terminal),
                Change::SetTerminalAccounts(&terminal.id, std::slice::from_ref(&binding)),
                Change::PutRole(&role, now()),
                Change::PutRoleAccount {
                    role: &role.id,
                    binding: &binding,
                },
            ])
            .unwrap();
        store.replace_project_accounts(&settings).unwrap();
    }
    let dir = Path::new(&old.account.home.path).join("sessions");
    fs::create_dir(&dir).unwrap();
    let meta = json!({"type": "session_meta", "payload": {
        "id": Uuid::now_v7(), "cwd": project.canonical_path.as_str()
    }});
    fs::write(dir.join("rollout-synthetic.jsonl"), format!("{meta}\n")).unwrap();
    let home = dir.parent().expect("fixture sessions directory has a home");
    let list = || {
        let past = crate::pty::lifecycle::past_sessions(
            &service,
            &db,
            &owner(),
            Some(&project.id),
            &PastQuery {
                client: AccountClient::Codex,
                role_key: None,
            },
        )
        .unwrap();
        eprintln!("history stages for a canonical launch transcript");
        service.report_past_history_stages(
            &project,
            AccountClient::Codex,
            home,
            &dir.join("rollout-synthetic.jsonl"),
            meta["payload"]["id"].as_str().unwrap(),
            &past,
        );
        past
    };
    let original_file_id = service
        .platform
        .paths
        .file_id(Path::new(&old.account.home.path))
        .unwrap();
    let saved_file_id = std::mem::replace(&mut old.file_id, original_file_id);
    store_row(&service, &old);
    let restored = list();
    assert_history_checkout_controls(&service, &project, AccountClient::Codex, &restored);
    assert_eq!(
        restored.sessions[0].account_id.as_deref(),
        Some(old.account.id.as_str())
    );
    old.file_id = saved_file_id;
    store_row(&service, &old);
    assert!(list().sessions.is_empty());
    let preview = service.profile_review(&old.account.id).unwrap();
    assert_eq!(preview["projects"][0]["id"], project.id);
    assert_eq!(preview["roles"][0]["id"], role.id);
    let id = preview["review_id"].as_str().unwrap();
    db.lock()
        .unwrap()
        .replace_project_accounts(&AccountProjectSettings {
            auto_move: true,
            ..settings.clone()
        })
        .unwrap();
    assert!(service.profile_confirm(&confirm(id), id, true).is_err());
    db.lock()
        .unwrap()
        .replace_project_accounts(&settings)
        .unwrap();
    let id = review(&service, &old);
    service.profile_confirm(&confirm(&id), &id, true).unwrap();
    let store = db.lock().unwrap();
    assert_eq!(
        store
            .role_account(&role.id, AccountClient::Codex)
            .unwrap()
            .as_deref(),
        Some(old.account.id.as_str())
    );
    assert_eq!(store.project_accounts(&project.id).unwrap(), settings);
    assert_eq!(
        store.terminal_accounts(&terminal.id).unwrap(),
        vec![binding]
    );
    assert_eq!(
        store.account_live_terminals(&old.account.id).unwrap(),
        vec![terminal.id]
    );
}

#[test]
fn a_healthy_created_codex_home_keeps_independent_shared_history() {
    let temp = tempfile::tempdir().unwrap();
    let service = open(temp.path());
    let old = changed(&service);
    let project = project(&service, &temp);
    let mut healthy = record(
        &service,
        AccountClient::Codex,
        &temp.path().join("healthy-home"),
    );
    healthy.account.home.origin = HomeOrigin::Created;
    let db = service.store_handle().unwrap();
    service
        .link_codex_home(healthy.canonical.as_path(), &healthy.account.id)
        .unwrap();
    store_row(&service, &healthy);
    let shared = service.shared_history(&healthy).unwrap();
    let meta = json!({"type": "session_meta", "payload": {
        "id": Uuid::now_v7(), "cwd": project.canonical_path.as_str()
    }});
    fs::write(
        shared.join("sessions/rollout-shared.jsonl"),
        format!("{meta}\n"),
    )
    .unwrap();
    assert!(service.shared_history(&old).is_none());
    let list = || {
        crate::pty::lifecycle::past_sessions(
            &service,
            &db,
            &owner(),
            Some(&project.id),
            &PastQuery {
                client: AccountClient::Codex,
                role_key: None,
            },
        )
        .unwrap()
    };
    let past = list();
    eprintln!("history stages for a canonical launch transcript");
    service.report_past_history_stages(
        &project,
        AccountClient::Codex,
        &shared,
        &shared.join("sessions/rollout-shared.jsonl"),
        meta["payload"]["id"].as_str().unwrap(),
        &past,
    );
    assert_history_checkout_controls(&service, &project, AccountClient::Codex, &past);
    assert_eq!(past.sessions.len(), 1);
    assert_eq!(
        past.sessions[0].account_id.as_deref(),
        Some(healthy.account.id.as_str())
    );

    let initial = Uuid::now_v7();
    let intermediate = Uuid::now_v7();
    let latest = Uuid::now_v7();
    let launch = json!({
        "client": AccountClient::Codex, "account_id": old.account.id, "session_id": initial,
        "adapter": {
            "binding": {"session": {"id": latest}},
            "leased_sessions": [initial, intermediate, latest],
        },
    });
    ended_codex_launch(&service, &project, &launch);

    let meta = json!({"type": "session_meta", "payload": {
        "id": intermediate, "cwd": project.canonical_path.as_str()
    }});
    fs::write(
        shared.join("sessions/rollout-intermediate.jsonl"),
        format!("{meta}\n"),
    )
    .unwrap();
    let after_launch = list();
    eprintln!("history stages for the canonical leased intermediate transcript");
    service.report_past_history_stages(
        &project,
        AccountClient::Codex,
        &shared,
        &shared.join("sessions/rollout-intermediate.jsonl"),
        meta["payload"]["id"].as_str().unwrap(),
        &after_launch,
    );
    assert_eq!(after_launch.sessions, past.sessions);

    let review_id = review(&service, &old);
    service
        .profile_confirm(&confirm(&review_id), &review_id, true)
        .unwrap();
    assert_eq!(list().sessions, past.sessions);
}

#[test]
fn a_healthy_created_home_keeps_independent_shared_history() {
    let temp = tempfile::tempdir().unwrap();
    let service = open(temp.path());
    let client = AccountClient::QwenCode;
    let default_home = service.platform.paths.home().join(client.plain_home());
    let mut old = record(&service, client, &default_home);
    old.account.home.origin = HomeOrigin::Created;
    old.account.is_default = true;
    old.file_id = different_id();
    store_row(&service, &old);
    let project = project(&service, &temp);
    let mut healthy = record(&service, client, &temp.path().join("healthy-home"));
    healthy.account.home.origin = HomeOrigin::Created;
    let db = service.store_handle().unwrap();
    let runtime = service.ensure_qwen_runtime().unwrap();
    store_row(&service, &healthy);
    let shared = service.shared_history(&healthy).unwrap();
    assert_eq!(
        shared.canonicalize().unwrap(),
        runtime.canonicalize().unwrap()
    );
    let chats = shared.join("projects/synthetic-project/chats");
    fs::create_dir_all(&chats).unwrap();
    let id = Uuid::now_v7();
    let message = json!({"type": "user", "sessionId": id, "cwd": project.canonical_path.as_str(),
        "message": {"parts": [{"text": "Shared fixture conversation"}]}});
    fs::write(chats.join(format!("{id}.jsonl")), format!("{message}\n")).unwrap();
    assert!(service.shared_history(&old).is_none());
    let past = crate::pty::lifecycle::past_sessions(
        &service,
        &db,
        &owner(),
        Some(&project.id),
        &PastQuery {
            client,
            role_key: None,
        },
    )
    .unwrap();
    eprintln!("history stages for a canonical launch transcript");
    service.report_past_history_stages(
        &project,
        client,
        &shared,
        &chats.join(format!("{id}.jsonl")),
        message["sessionId"].as_str().unwrap(),
        &past,
    );
    assert_history_checkout_controls(&service, &project, client, &past);
    assert_eq!(past.sessions.len(), 1);
    assert_eq!(
        past.sessions[0].account_id.as_deref(),
        Some(healthy.account.id.as_str())
    );
}

#[test]
fn a_changed_qwen_home_cannot_lift_an_expired_sign_in() {
    let temp = tempfile::tempdir().unwrap();
    let service = open(temp.path());
    let mut row = record(
        &service,
        AccountClient::QwenCode,
        &service.platform.paths.home().join(".qwen"),
    );
    row.account.sign_in.state = SignInState::Expired;
    row.account.sign_in.source = SignInSource::Session;
    store_row(&service, &row);
    fs::write(
        Path::new(&row.account.home.path).join("oauth_creds.json"),
        "{}",
    )
    .unwrap();
    let db = service.store_handle().unwrap();
    let terminal_id = Uuid::now_v7().to_string();
    let connection =
        rusqlite::Connection::open(service.platform.paths.dirs().state.join("ade.sqlite3"))
            .unwrap();
    connection
        .execute(
            "INSERT INTO terminals (id, cwd, cwd_canonical, shell_program, shell_args,
            env_names, cols, rows, state, generation, position, created_at, updated_at)
         VALUES (?1, ?2, ?2, 'synthetic-shell', '[]', '[]', 80, 24, 'running', 1, 0, ?3, ?3)",
            rusqlite::params![terminal_id, row.canonical.as_str(), now()],
        )
        .unwrap();
    let launch = json!({"client": row.account.client, "account_id": row.account.id, "resolved_by": ResolvedBy::Explicit});
    connection
        .execute(
            "INSERT INTO generations (terminal_id, n, state, boot, unit_kind, cwd_canonical,
            core_instance, started_at, launch)
         VALUES (?1, 1, 'running', 'synthetic-boot', 'unknown', ?2, 'synthetic-core', ?3, ?4)",
            rusqlite::params![
                terminal_id,
                row.canonical.as_str(),
                now(),
                launch.to_string()
            ],
        )
        .unwrap();
    drop(connection);

    let changed_file_id = different_id();
    let healthy_file_id = std::mem::replace(&mut row.file_id, changed_file_id);
    store_row(&service, &row);
    let mut store = db.lock().unwrap();
    service
        .record_qwen_effect(&mut store, &terminal_id, 1, Effect::SignedIn, now())
        .unwrap();
    assert_eq!(
        store
            .account(&row.account.id)
            .unwrap()
            .unwrap()
            .account
            .sign_in
            .state,
        SignInState::Expired
    );
    row.file_id = healthy_file_id;
    store.apply(&[Change::PutAccount(&row)]).unwrap();
    service
        .record_qwen_effect(&mut store, &terminal_id, 1, Effect::SignedIn, now())
        .unwrap();
    assert_eq!(
        store
            .account(&row.account.id)
            .unwrap()
            .unwrap()
            .account
            .sign_in
            .state,
        SignInState::Configured
    );
}
