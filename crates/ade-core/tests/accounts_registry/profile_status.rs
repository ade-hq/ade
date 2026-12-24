use std::{
    fs::File,
    io::{self, ErrorKind},
    sync::mpsc,
};

use ade_platform::{
    AdeDirs, CanonicalPath, CaseSensitivity, FileId, LongPathSupport, NameProblem, Paths,
    Rendezvous,
};

use super::*;

const CATALOGUE: &[&str] = &["accounts", "account_model_catalog"];
const PROFILE_STATUS: &[&str] = &[
    "accounts",
    "account_model_catalog",
    "account_profile_status",
];

fn connect(fx: &Fixture, requested: &[&str], expected: &[&str]) -> Box<dyn IpcStream> {
    let mut connection = fx.core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(requested);
    fx.core.write(&mut *connection, &greeting);
    let welcome = fx.core.read(&mut *connection);
    assert_eq!(welcome["features"], json!(expected));
    connection
}

fn codex_status(ctx: &ProcCtx, signed_in: bool) {
    assert_eq!(codex_request(ctx)["method"], "account/read");
    let account = signed_in
        .then(|| json!({"type":"chatgpt","email":"fixture@example.invalid","planType":"pro"}));
    codex_reply(ctx, json!({"account":account,"requiresOpenaiAuth":true}));
}

fn write_catalogue(home: &Path, model: &str) {
    fs::write(home.join("config.toml"), format!("model = \"{model}\"\n")).unwrap();
    fs::write(
        home.join("models_cache.json"),
        json!({
            "client_version":"0.178.0",
            "identity":model,
            "fetched_at":"2026-01-01T00:00:00Z",
            "models":[{"slug":model,"visibility":"list"}],
        })
        .to_string(),
    )
    .unwrap();
}

fn assert_unavailable(result: &Value, account: Option<&str>, reason: &str) {
    assert_eq!(result["default_model"], Value::Null);
    assert_eq!(result["models"], json!([]));
    assert!(result.get("refresh_throttled").is_none());
    assert_eq!(
        result["catalog"],
        json!({
            "account_id":account,"account_kind":account.map(|_| "subscription"),
            "source":null,"fetched_at":null,"stale_at":null,"published_on":null,
            "refreshable":false,"status":"unavailable","error":reason,
        })
    );
}

// FakePaths has no file-ID fault. Deny only the selected profile's identity lookup
// to exercise the permission branch on each host regardless of ACLs or privileges.
struct DeniedFileId {
    paths: Arc<dyn Paths>,
    home: PathBuf,
}

impl Paths for DeniedFileId {
    fn home(&self) -> &Path {
        self.paths.home()
    }

    fn dirs(&self) -> &AdeDirs {
        self.paths.dirs()
    }

    fn rendezvous(&self) -> Result<Rendezvous, PlatformError> {
        self.paths.rendezvous()
    }

    fn projects_root_default(&self) -> PathBuf {
        self.paths.projects_root_default()
    }

    fn ensure_private_dir(&self, dir: &Path) -> Result<(), PlatformError> {
        self.paths.ensure_private_dir(dir)
    }

    fn ensure_private_file(&self, file: &File) -> Result<(), PlatformError> {
        self.paths.ensure_private_file(file)
    }

    fn empty_dir(&self) -> Result<PathBuf, PlatformError> {
        self.paths.empty_dir()
    }

    fn canonicalize(&self, path: &Path) -> Result<CanonicalPath, PlatformError> {
        self.paths.canonicalize(path)
    }

    fn is_within(&self, root: &CanonicalPath, path: &CanonicalPath) -> bool {
        self.paths.is_within(root, path)
    }

    fn file_id(&self, path: &Path) -> Result<FileId, PlatformError> {
        if path == self.home.as_path() {
            return Err(PlatformError::Io {
                op: "read a directory identity",
                source: io::Error::from(ErrorKind::PermissionDenied),
            });
        }
        self.paths.file_id(path)
    }

    fn case_sensitivity(&self, dir: &Path) -> Result<CaseSensitivity, PlatformError> {
        self.paths.case_sensitivity(dir)
    }

    fn check_slug(&self, name: &str) -> Result<(), NameProblem> {
        self.paths.check_slug(name)
    }

    fn sync_file(&self, file: &File) -> Result<(), PlatformError> {
        self.paths.sync_file(file)
    }

    fn durable_rename(&self, from: &Path, to: &Path) -> Result<(), PlatformError> {
        self.paths.durable_rename(from, to)
    }

    fn sync_dir(&self, dir: &Path) -> Result<(), PlatformError> {
        self.paths.sync_dir(dir)
    }

    fn long_paths(&self) -> LongPathSupport {
        self.paths.long_paths()
    }

    fn bundled_exe(&self, name: &str) -> Result<PathBuf, PlatformError> {
        self.paths.bundled_exe(name)
    }
}

#[test]
fn profile_status_requires_both_features_and_preserves_the_old_wire() {
    let mut fx = Fixture::new();
    for (requested, expected) in [
        (&PROFILE_STATUS[1..], &CATALOGUE[..0]),
        (&["accounts", "account_profile_status"][..], &CATALOGUE[..1]),
    ] {
        let mut connection = connect(&fx, requested, expected);
        let refresh = fx.core.request(
            &mut *connection,
            1,
            "account.model_options_refresh",
            json!({"client":"codex","account_id":Uuid::now_v7(),"mode":"force"}),
        );
        refusal(refresh, "unknown_op");
    }

    let home = fx.dir("catalogue-home");
    write_catalogue(&home, "original-model");
    let probes = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&probes);
    let replaced = Arc::new(AtomicBool::new(false));
    let foreign = Arc::clone(&replaced);
    fx.fake_codex(move |ctx, args| {
        calls.fetch_add(1, Ordering::SeqCst);
        assert_eq!(args, ["app-server"]);
        // The folder of the same person would come back by itself (accounts.md 1.3).
        if foreign.load(Ordering::SeqCst) {
            assert_eq!(codex_request(&ctx)["method"], "account/read");
            let account =
                json!({"type":"chatgpt","email":"other@example.invalid","planType":"pro"});
            codex_reply(&ctx, json!({"account":account,"requiresOpenaiAuth":true}));
        } else {
            codex_status(&ctx, true);
        }
    });
    let account = fx.register("codex", &home);
    let id = account_id(&account);
    let paths = &fx.core.client.paths;
    let original = paths.file_id(&home).unwrap();
    let original_path = paths.canonicalize(&home).unwrap();
    let path_id: FileId = serde_json::from_value(Value::String(format!(
        "path:{}",
        fs::canonicalize(&home).unwrap().display()
    )))
    .unwrap();
    let parked = home.with_extension("original");
    fs::rename(&home, &parked).unwrap();
    fs::create_dir(&home).unwrap();
    write_catalogue(&home, "replacement-model");
    assert_eq!(paths.canonicalize(&home).unwrap(), original_path);
    let replacement = paths.file_id(&home).unwrap();
    if original == path_id {
        // The path-based fake keeps its ID across replacement. Give the saved
        // registration a distinct synthetic identity.
        assert_eq!(replacement, original);
        assert_eq!(
            fx.db()
                .execute(
                    "UPDATE accounts SET home_file_id = ?1 WHERE id = ?2",
                    params!["old-synthetic-file-id", id],
                )
                .unwrap(),
            1
        );
    } else {
        assert_ne!(replacement, original);
    }

    replaced.store(true, Ordering::SeqCst);
    // The start asks the replaced folder once, and nothing after it does.
    let before = probes.load(Ordering::SeqCst) + 1;
    fx.restart();
    home_moves::wait_until(|| probes.load(Ordering::SeqCst) == before);
    let mut current = connect(&fx, PROFILE_STATUS, PROFILE_STATUS);
    let mut old = connect(&fx, CATALOGUE, CATALOGUE);
    let args = json!({"client":"codex","account_id":id});
    for (index, reason) in [
        "profile_changed",
        "profile_missing",
        "profile_not_directory",
    ]
    .into_iter()
    .enumerate()
    {
        let request_id = index as u32 + 1;
        let modern = ok(fx.core.request(
            &mut *current,
            request_id,
            "account.model_options",
            args.clone(),
        ));
        assert_unavailable(&modern, Some(id), reason);
        let older =
            ok(fx
                .core
                .request(&mut *old, request_id, "account.model_options", args.clone()));
        assert_unavailable(&older, Some(id), "auth_required");
        assert_eq!(
            ok(fx.read("account.model_options", args.clone())),
            json!({"default_model":null,"models":[],"efforts":older["efforts"]})
        );
        if index == 0 {
            fs::remove_dir_all(&home).unwrap();
        } else if index == 1 {
            fs::write(&home, b"ordinary file").unwrap();
        }
    }
    assert_eq!(probes.load(Ordering::SeqCst), before);
}

#[test]
fn unreadable_binding_and_actual_sign_out_are_distinct() {
    let mut fx = Fixture::new();
    let home = fx.dir("unreadable-profile");
    let unsupported_home = fx.dir("unsupported-profile");
    let signed_out_home = fx.dir("signed-out-profile");
    fx.fake_codex(|ctx, args| {
        assert_eq!(args, ["app-server"]);
        codex_status(&ctx, true);
    });
    let denied = fx.register("codex", &home);
    let unsupported = fx.register("codex", &unsupported_home);
    fs::write(
        unsupported_home.join("config.toml"),
        "openai_base_url = \"https://fixture.invalid\"\n",
    )
    .unwrap();
    fx.fake_codex(|ctx, args| {
        assert_eq!(args, ["app-server"]);
        codex_status(&ctx, false);
    });
    let signed_out = fx.register("codex", &signed_out_home);
    assert_eq!(signed_out["sign_in"]["state"], "signed_out");
    fs::remove_dir(&signed_out_home).unwrap();
    assert_eq!(fx.core.stop(&mut *fx.control)["code"], "shutting_down");
    let mut platform = fx.machine.another_instance();
    let canonical = platform.paths.canonicalize(&home).unwrap();
    platform.paths = Arc::new(DeniedFileId {
        paths: platform.paths.clone(),
        home: canonical.as_path().to_owned(),
    });
    (fx.core, fx.control) =
        Fixture::launch_core(platform, &fx.machine, &fx.environment, &fx.launches);

    let mut picker = connect(&fx, PROFILE_STATUS, PROFILE_STATUS);
    for (request_id, account, reason) in [
        (1, &denied, "profile_unreadable"),
        (2, &signed_out, "auth_required"),
        (3, &unsupported, "unsupported"),
    ] {
        let id = account_id(account);
        let options = ok(fx.core.request(
            &mut *picker,
            request_id,
            "account.model_options",
            json!({"client":"codex","account_id":id}),
        ));
        assert_unavailable(&options, Some(id), reason);
    }
    let unregistered = ok(fx.core.request(
        &mut *picker,
        4,
        "account.model_options",
        json!({"client":"qwen_code"}),
    ));
    assert_eq!(unregistered["catalog"]["error"], Value::Null);
    assert_eq!(unregistered["catalog"]["account_id"], Value::Null);
}

fn pause_version_probe(fx: &Fixture) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (started, during) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let resume = Mutex::new(resume);
    fx.fake_codex(move |ctx, args| {
        assert_eq!(args, ["--version"]);
        started.send(()).unwrap();
        resume
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        ctx.write_out(b"codex-cli 0.178.0\n").unwrap();
    });
    (during, release)
}

#[test]
fn refresh_rechecks_the_registered_profile_after_delayed_discovery() {
    let mut fx = Fixture::new();
    let home = fx.dir("refresh-profile");
    write_catalogue(&home, "old-model");
    fx.fake_codex(|ctx, args| {
        assert_eq!(args, ["app-server"]);
        codex_status(&ctx, true);
    });
    let account = fx.register("codex", &home);
    let id = account_id(&account);
    let (during, release) = pause_version_probe(&fx);

    let mut picker = connect(&fx, PROFILE_STATUS, PROFILE_STATUS);
    fx.core.write(
        &mut *picker,
        &json!({"t":"req","id":1,"op":"account.model_options_refresh",
            "args":{"client":"codex","account_id":id,"mode":"force"}}),
    );
    during.recv_timeout(Duration::from_secs(5)).unwrap();
    fs::rename(&home, home.with_extension("original")).unwrap();
    release.send(()).unwrap();
    assert_unavailable(&ok(fx.core.read(&mut *picker)), Some(id), "profile_missing");
}

#[test]
fn a_changed_selection_drops_the_previous_account_before_explaining_profile_status() {
    let mut fx = Fixture::new();
    let home = fx.dir("first-profile");
    let next_home = fx.dir("next-profile");
    write_catalogue(&home, "old-model");
    fx.fake_codex(|ctx, args| {
        assert_eq!(args, ["app-server"]);
        codex_status(&ctx, true);
    });
    let first = fx.register("codex", &home);
    assert_eq!(first["is_default"], true);
    let next = fx.register("codex", &next_home);
    let (during, release) = pause_version_probe(&fx);
    let mut picker = connect(&fx, PROFILE_STATUS, PROFILE_STATUS);
    fx.core.write(
        &mut *picker,
        &json!({"t":"req","id":1,"op":"account.model_options","args":{"client":"codex"}}),
    );
    during.recv_timeout(Duration::from_secs(5)).unwrap();
    ok(fx.read("account.set_default", json!({"account_id":next["id"]})));
    fs::remove_dir(&next_home).unwrap();
    release.send(()).unwrap();
    assert_unavailable(&ok(fx.core.read(&mut *picker)), None, "auth_required");
}
