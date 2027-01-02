//! What a refusal names: the file or the variable and its kind, and nothing that is written there.

use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use ade_platform::fake::{FakeConfig, platform};
use serde_json::json;

use super::*;
use crate::homes::fs::{Entry, Meta};

/// One answer of a file: with the token of a subscription as another payer, or without it.
fn claude_config(fs: &dyn HomeFs, root: &Path, file: &str, token: bool) -> Shown {
    let says = claude_file(fs, root, file);
    if token { says.beside_a_token } else { says.any }
}

/// Stands for a key, a token or an address.
const VALUE: &str = "fixture-value-that-nobody-may-see";

struct Files {
    root: tempfile::TempDir,
    fs: StdFs,
}

impl Files {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = platform(FakeConfig::new(root.path())).unwrap();
        let fs = StdFs::new(Arc::clone(&platform.paths));
        Self { root, fs }
    }

    fn path(&self, file: &str) -> PathBuf {
        self.root.path().join(file)
    }

    fn claude(&self, written: impl AsRef<[u8]>, token: bool) -> Shown {
        fs::write(self.path("settings.json"), written).unwrap();
        claude_config(&self.fs, self.root.path(), "settings.json", token)
    }

    fn codex(&self, written: &str) -> Shown {
        fs::write(self.path("config.toml"), written).unwrap();
        codex_config(&self.fs, self.root.path(), "config.toml", &mut Vec::new())
    }

    #[track_caller]
    fn names(&self, shown: Shown, file: &str, kind: Kind) {
        assert_eq!(shown, Err(in_file(kind, &self.path(file))));
        assert!(!format!("{shown:?}").contains(VALUE), "{shown:?}");
    }
}

fn with(name: &str) -> String {
    json!({"env": {name: VALUE}}).to_string()
}

#[test]
fn a_settings_file_is_named_with_what_pays_there() {
    let files = Files::new();
    for (name, kind) in [
        ("ANTHROPIC_API_KEY", Kind::Key),
        ("anthropic_api_key", Kind::Key),
        ("ANTHROPIC_BASE_URL", Kind::Address),
        ("ANTHROPIC_AUTH_TOKEN", Kind::Way),
        ("ANTHROPIC_PROFILE", Kind::Way),
        ("ANTHROPIC_CUSTOM_HEADERS", Kind::Way),
        ("CLAUDE_CODE_USE_BEDROCK", Kind::Way),
        ("CLAUDE_CODE_USE_MANTLE", Kind::Way),
        ("CLAUDE_CODE_USE_ANTHROPIC_AWS", Kind::Way),
        ("CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD", Kind::Way),
        ("ANTHROPIC_FEDERATION_RULE_ID", Kind::Way),
        ("ANTHROPIC_CONFIG_DIR", Kind::Way),
    ] {
        println!("{name}");
        files.names(files.claude(with(name), true), "settings.json", kind);
    }
    let command = json!({"apiKeyHelper": VALUE}).to_string();
    files.names(
        files.claude(command, true),
        "settings.json",
        Kind::KeyCommand,
    );
    // These work only beside a provider, and the last is no name of Claude Code's.
    for name in [
        "ANTHROPIC_AWS_WORKSPACE_ID",
        "ANTHROPIC_MODEL",
        "MY_ANTHROPIC_API_KEY",
    ] {
        assert_eq!(files.claude(with(name), true), Ok(()), "{name}");
    }
}

/// `claude setup-token` makes the token of the person's own subscription.
#[test]
fn the_token_of_a_subscription_leaves_an_agent_at_work_only_where_it_stands_alone() {
    let files = Files::new();
    let alone = with(CLAUDE_TOKEN);
    assert_eq!(files.claude(&alone, true), Ok(()));
    files.names(files.claude(&alone, false), "settings.json", Kind::Way);

    let beside = |name: &str| json!({"env": {CLAUDE_TOKEN: VALUE, name: VALUE}}).to_string();
    for (name, kind) in [
        (CLAUDE_KEY, Kind::Key),
        ("ANTHROPIC_AUTH_TOKEN", Kind::Way),
        (CLAUDE_ADDRESS, Kind::Address),
    ] {
        files.names(files.claude(beside(name), true), "settings.json", kind);
        // For everybody else the token is one more way to pay, and that stands above the others.
        files.names(
            files.claude(beside(name), false),
            "settings.json",
            Kind::Way,
        );
    }
    let command = json!({"env": {CLAUDE_TOKEN: VALUE}, "apiKeyHelper": VALUE}).to_string();
    files.names(
        files.claude(command, true),
        "settings.json",
        Kind::KeyCommand,
    );
}

/// Where the requests go somewhere else, a key beside the address does not say who pays.
#[test]
fn another_address_or_way_to_pay_stands_above_a_key_beside_it() {
    let files = Files::new();
    let settings =
        json!({"apiKeyHelper": VALUE, "env": {CLAUDE_KEY: VALUE, CLAUDE_ADDRESS: VALUE}});
    files.names(
        files.claude(settings.to_string(), true),
        "settings.json",
        Kind::Address,
    );
    let key = || Err(in_file(Kind::Key, &files.path("one.json")));
    let address = || Err(in_file(Kind::Address, &files.path("two.json")));
    let unreadable = || Err(in_file(Kind::Unreadable, &files.path("three.json")));
    assert_eq!(first_of([Ok(()), key(), address()]), address());
    assert_eq!(first_of([key(), address(), unreadable()]), unreadable());
    assert_eq!(first_of([Err(NoPlan::Unproven), key()]), key());
    assert_eq!(first_of([Ok(()), Ok(())]), Ok(()));
}

#[test]
fn a_file_that_cannot_be_read_is_named_without_a_word_of_it() {
    let files = Files::new();
    let cut = format!(r#"{{"env": {{"ANTHROPIC_API_KEY": "{VALUE}"#);
    let list = format!(r#"["{VALUE}"]"#);
    let env = json!({"env": VALUE}).to_string();
    for written in [cut.as_bytes(), list.as_bytes(), env.as_bytes(), b"\xff"] {
        files.names(
            files.claude(written, true),
            "settings.json",
            Kind::Unreadable,
        );
    }
    let config = format!("openai_base_url = {VALUE}");
    files.names(files.codex(&config), "config.toml", Kind::Unreadable);

    fs::remove_file(files.path("settings.json")).unwrap();
    fs::create_dir(files.path("settings.json")).unwrap();
    let folder = claude_config(&files.fs, files.root.path(), "settings.json", true);
    files.names(folder, "settings.json", Kind::Unreadable);
    let absent = claude_config(&files.fs, files.root.path(), "absent.json", true);
    assert_eq!(absent, Ok(()));
}

#[test]
fn a_variable_of_the_environment_is_named_without_its_value() {
    let mut env = Environment::new();
    assert_eq!(first_of(claude_environment(&env)), Ok(()));
    env.set("ANTHROPIC_MODEL", VALUE);
    assert_eq!(first_of(claude_environment(&env)), Ok(()));
    for (name, kind) in [
        (CLAUDE_ADDRESS, Kind::Address),
        ("CLAUDE_CODE_USE_MANTLE", Kind::Way),
    ] {
        env.set(name, VALUE);
        let shown = first_of(claude_environment(&env));
        assert_eq!(shown, Err(in_environment(kind, name)));
        assert!(!format!("{shown:?}").contains(VALUE), "{shown:?}");
    }
}

#[test]
fn a_codex_config_is_named_where_it_sets_another_payer() {
    let files = Files::new();
    for written in [
        format!("model_provider = \"{VALUE}\""),
        format!("openai_base_url = \"{VALUE}\""),
        format!("chatgpt_base_url = \"{VALUE}\""),
        "forced_login_method = \"api\"".into(),
    ] {
        files.names(files.codex(&written), "config.toml", Kind::Way);
    }
    let written = "profile = \"work\"";
    assert_eq!(files.codex(written), Err(NoPlan::Unproven), "{written}");
    for written in [
        "",
        "model_provider = \"openai\"",
        "forced_login_method = \"chatgpt\"",
        "sqlite_home = \"elsewhere\"",
    ] {
        assert_eq!(files.codex(written), Ok(()), "{written}");
    }
}

#[test]
fn a_codex_move_cannot_use_another_sqlite_store() {
    let files = Files::new();
    fs::write(files.path("config.toml"), "sqlite_home = 'elsewhere'").unwrap();
    assert_eq!(
        check_codex_config(
            &files.fs,
            files.root.path(),
            "config.toml",
            &mut Vec::new(),
            false,
        ),
        Err(NoPlan::Unproven),
    );
}

#[test]
fn the_codex_profile_that_is_selected_is_named_where_it_sets_another_payer() {
    let files = Files::new();
    let work = |profile: &str| format!("profile = \"work\"\n[profiles.work]\n{profile}\n");
    for written in [
        work(&format!("model_provider = \"{VALUE}\"")),
        work(&format!("chatgpt_base_url = \"{VALUE}\"")),
    ] {
        files.names(files.codex(&written), "config.toml", Kind::Way);
    }
    for written in [
        work("model = \"some-model\""),
        work("model_provider = \"openai\""),
        // Codex reads neither key in a profile.
        work("forced_login_method = \"api\""),
        work(&format!("openai_base_url = \"{VALUE}\"")),
        // Another profile is selected, and this file does not hold it.
        format!("profile = \"home\"\n[profiles.work]\nmodel_provider = \"{VALUE}\"\n"),
    ] {
        assert_eq!(files.codex(&written), Err(NoPlan::Unproven), "{written}");
    }
}

const AGY_QUOTA_AT: i64 = 1_000_000;

fn antigravity_quota() -> Vec<AccountLimitWindow> {
    [
        "Gemini Models.weekly",
        "Gemini Models.5h",
        "Claude and GPT models.weekly",
        "Claude and GPT models.5h",
    ]
    .into_iter()
    .map(|name| AccountLimitWindow {
        name: name.into(),
        model: None,
        used_percent: Some(10.into()),
        resets_at: Some(crate::supervisor::timestamp(AGY_QUOTA_AT + 60_000)),
        window_minutes: None,
        reached: false,
    })
    .collect()
}

#[test]
fn an_unused_antigravity_window_needs_no_reset_time() {
    let mut quota = antigravity_quota();
    quota[0].used_percent = Some(0.into());
    quota[0].resets_at = None;
    assert_eq!(antigravity_windows(&quota, None, AGY_QUOTA_AT), Ok(()));
}

#[test]
fn a_used_antigravity_window_needs_a_reset_time() {
    let mut quota = antigravity_quota();
    quota[0].resets_at = None;
    assert_eq!(
        antigravity_windows(&quota, None, AGY_QUOTA_AT),
        Err(AntigravityRefusal::SubscriptionUnverified)
    );
}

#[test]
fn an_antigravity_window_with_a_past_reset_does_not_prove_the_subscription() {
    let mut quota = antigravity_quota();
    quota[0].used_percent = Some(0.into());
    quota[0].resets_at = Some(crate::supervisor::timestamp(AGY_QUOTA_AT - 1));
    assert_eq!(
        antigravity_windows(&quota, None, AGY_QUOTA_AT),
        Err(AntigravityRefusal::SubscriptionUnverified)
    );
}

#[test]
fn antigravity_path_alias_finds_the_observed_version() {
    let root = tempfile::tempdir().unwrap();
    let (platform, machine) = platform(FakeConfig::new(root.path())).unwrap();
    let bin = root.path().join("bin");
    fs::create_dir(&bin).unwrap();
    fs::create_dir_all(platform.paths.home()).unwrap();
    let client = AccountClient::Antigravity;
    let program = bin.join(client.program());
    fs::write(&program, "fixture Antigravity executable").unwrap();
    machine.register_program(
        &program,
        Arc::new(|ctx, args| {
            assert_eq!(args, ["--version"]);
            ctx.write_out(b"1.5.32\n").unwrap();
        }),
    );
    let canonical = platform.paths.canonicalize(&program).unwrap();
    let alias = root.path().join("path-alias");
    let search = if ade_platform::fake::fixture_file_symlink(&bin, &alias).unwrap() {
        alias
    } else {
        // On Windows std returns the extended path spelling.
        bin.canonicalize().unwrap()
    };
    let mut env = Environment::new();
    env.set("PATH", search.as_os_str());
    assert_ne!(
        detection::program(&platform, client, &env).unwrap(),
        canonical.as_path()
    );

    let guard = platform.lifetime.acquire_instance().unwrap();
    let projects = platform.paths.canonicalize(root.path()).unwrap();
    let service = Service::new(
        platform,
        guard,
        projects,
        crate::ipc::default_limits(),
        crate::pty::Manager::new(8192, 32, Duration::from_secs(1)),
    )
    .unwrap();
    // The model reader records the version under the canonical executable.
    assert_eq!(
        versions::verified_program(
            &service,
            client,
            canonical.as_path().to_owned(),
            &env,
            Duration::from_secs(5),
        )
        .as_deref(),
        Some("1.5.32")
    );
    assert_eq!(
        antigravity_version(&service, &env, None),
        Ok(()),
        "the PATH spelling should find the version without running the client again"
    );
}

/// Somebody writes the settings right after each read of them.
struct WrittenAfterARead {
    fs: StdFs,
    file: PathBuf,
    next: String,
    reads: AtomicUsize,
}

impl HomeFs for WrittenAfterARead {
    fn metadata(&self, path: &Path) -> io::Result<Meta> {
        self.fs.metadata(path)
    }

    fn read_dir(&self, path: &Path) -> io::Result<Vec<Entry>> {
        self.fs.read_dir(path)
    }

    fn read(&self, path: &Path, limit: u64) -> io::Result<Vec<u8>> {
        let read = self.fs.read(path, limit);
        if path.ends_with("settings.json") {
            self.reads.fetch_add(1, Ordering::SeqCst);
            fs::write(&self.file, &self.next).unwrap();
        }
        read
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        self.fs.canonicalize(path)
    }
}

/// Event: an editor writes another payer into the settings while adehq looks for a token there. No
/// version of the file names a token, so none is found.
#[test]
fn a_payer_written_between_two_looks_is_no_token() {
    let files = Files::new();
    let (home, project) = (files.path("home"), files.path("project"));
    for folder in [&home, &project] {
        fs::create_dir_all(folder).unwrap();
    }
    let mut env = Environment::new();
    env.set("ProgramFiles", files.path("programs").as_os_str());
    for (first, next, token) in [
        ("{}".to_owned(), with(CLAUDE_ADDRESS), false),
        (with(CLAUDE_TOKEN), with(CLAUDE_KEY), true),
        (with(CLAUDE_KEY), with(CLAUDE_TOKEN), false),
    ] {
        let file = home.join("settings.json");
        fs::write(&file, &first).unwrap();
        let (platform, _) = platform(FakeConfig::new(files.root.path())).unwrap();
        let written = WrittenAfterARead {
            fs: StdFs::new(Arc::clone(&platform.paths)),
            file,
            next,
            reads: AtomicUsize::new(0),
        };
        let found = only_a_token(&written, &home, &project, &env);
        assert_eq!(found, token, "{first}");
        assert_eq!(written.reads.load(Ordering::SeqCst), 1, "{first}");
    }
}

const ADOPTED_THREAD: &str = "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a";

struct AdoptedHistory {
    service: Service,
    home: PathBuf,
    _root: tempfile::TempDir,
}

impl AdoptedHistory {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = platform(FakeConfig::new(root.path())).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let projects = platform.paths.canonicalize(root.path()).unwrap();
        let service = Service::new(
            platform,
            guard,
            projects,
            crate::ipc::default_limits(),
            crate::pty::Manager::new(8192, 32, Duration::from_secs(1)),
        )
        .unwrap();
        let home = root.path().join("added");
        fs::create_dir(&home).unwrap();
        Self {
            service,
            home,
            _root: root,
        }
    }

    fn provider(&self) -> Result<Option<bool>, NoPlan> {
        resume_codex_provider(
            &self.service,
            &self.home,
            &self.home,
            &Environment::new(),
            (ADOPTED_THREAD, CodexResumeStore::Adopted),
        )
    }

    fn rollout(home: &Path) -> PathBuf {
        let sessions = home.join("sessions");
        fs::create_dir_all(&sessions).unwrap();
        sessions.join(format!(
            "rollout-2026-12-18T00-00-00-{ADOPTED_THREAD}.jsonl"
        ))
    }

    fn write_rollout(home: &Path) -> PathBuf {
        let path = Self::rollout(home);
        let header = json!({
            "type": "session_meta",
            "payload": { "id": ADOPTED_THREAD, "model_provider": "openai" },
        });
        fs::write(&path, format!("{header}\n")).unwrap();
        path
    }

    fn write_database(database: &Path, provider: &str) {
        fs::create_dir_all(database.parent().unwrap()).unwrap();
        let db = Connection::open(database).unwrap();
        db.execute_batch("CREATE TABLE threads (id TEXT PRIMARY KEY, model_provider TEXT)")
            .unwrap();
        db.execute(
            "INSERT INTO threads (id, model_provider) VALUES (?1, ?2)",
            [ADOPTED_THREAD, provider],
        )
        .unwrap();
    }
}

#[test]
fn an_adopted_thread_missing_at_home_does_not_use_the_shared_rollout() {
    let history = AdoptedHistory::new();
    let shared = history.service.ensure_codex_store().unwrap();
    AdoptedHistory::write_rollout(&shared);
    assert!(codex_saved_openai(&history.service, ADOPTED_THREAD));
    assert_eq!(history.provider(), Ok(None));
}

#[test]
fn an_unreadable_adopted_rollout_cannot_prove_the_payer() {
    let history = AdoptedHistory::new();
    fs::write(AdoptedHistory::rollout(&history.home), [0xff, b'\n']).unwrap();
    assert_eq!(history.provider(), Ok(None));
}

#[test]
fn an_adopted_rollout_link_cannot_supply_the_payer() {
    let history = AdoptedHistory::new();
    let shared = history.service.ensure_codex_store().unwrap();
    let outside = AdoptedHistory::write_rollout(&shared);
    let inside = AdoptedHistory::rollout(&history.home);
    if ade_platform::fake::fixture_file_symlink(&outside, &inside).unwrap() {
        assert_eq!(history.provider(), Ok(None));
    }
}

#[test]
fn an_adopted_state_database_link_cannot_supply_the_payer() {
    let history = AdoptedHistory::new();
    AdoptedHistory::write_rollout(&history.home);
    assert_eq!(history.provider(), Ok(Some(true)));
    let shared = history.service.ensure_codex_store().unwrap();
    let outside = shared.join("sqlite").join(CODEX_STATE_DB);
    AdoptedHistory::write_database(&outside, "openai");
    let inside = history.home.join(CODEX_STATE_DB);
    if ade_platform::fake::fixture_file_symlink(&outside, &inside).unwrap() {
        assert_eq!(history.provider(), Ok(None));
    }
}

#[test]
fn an_explicit_adopted_sqlite_home_supplies_the_payer() {
    let history = AdoptedHistory::new();
    AdoptedHistory::write_rollout(&history.home);
    AdoptedHistory::write_database(&history.home.join(CODEX_STATE_DB), "openai");
    AdoptedHistory::write_database(
        &history.home.join("configured").join(CODEX_STATE_DB),
        "local-ollama",
    );
    assert_eq!(history.provider(), Ok(Some(true)));
    fs::write(
        history.home.join("config.toml"),
        "sqlite_home = 'configured'\n",
    )
    .unwrap();
    assert_eq!(history.provider(), Ok(Some(false)));
}
