use std::{
    fs,
    io::{ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
    time::Duration,
};

use ade_platform::{Interaction, SecretKey, fake};
use serde_json::json;
use uuid::Uuid;

use super::*;
use crate::{
    ipc::default_limits,
    notifications::{Language, key_route_text},
    pty::Manager,
    store::{Change, TerminalRecord},
    wire::{
        common::{ErrorCode, Size},
        terminals::{Shell, State},
    },
};

const BOUND: Duration = Duration::from_secs(2);

struct Fixture {
    root: tempfile::TempDir,
    service: Arc<Service>,
    store: Mutex<Store>,
    env: Environment,
    key: SecretKey,
    synthetic: SecretValue,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().canonicalize().unwrap();
        let (platform, _) = fake::platform(fake::FakeConfig::new(&path)).unwrap();
        let cwd = platform.paths.canonicalize(&path).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Mutex::new(Store::open(platform.paths.as_ref(), &guard).unwrap());
        let service = Arc::new(
            Service::new(
                platform,
                guard,
                cwd,
                default_limits(),
                Manager::new(4096, 10, BOUND),
            )
            .unwrap(),
        );
        let key = SecretKey {
            account: format!("account-key:stand-in:{}", Uuid::now_v7()),
        };
        let synthetic =
            SecretValue::new(format!("stand-in-{}", Uuid::now_v7()).into_bytes()).unwrap();
        service
            .platform
            .secrets
            .set(&key, "Stand-in", &synthetic, Interaction::NotAllowed)
            .unwrap();
        let mut env = Environment::new();
        env.set("ProgramFiles", path.join("ProgramFiles"));
        env.set("ProgramData", path.join("ProgramData"));
        let checkout = path.join("main");
        let admin = checkout.join(".git/worktrees/worktree");
        fs::create_dir_all(&admin).unwrap();
        fs::write(checkout.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(admin.join("commondir"), "../..\n").unwrap();
        fs::create_dir(path.join("worktree")).unwrap();
        fs::create_dir(path.join("home")).unwrap();
        fs::write(
            path.join("worktree/.git"),
            format!("gitdir: {}\n", admin.display()),
        )
        .unwrap();
        Self {
            root,
            service,
            store,
            env,
            key,
            synthetic,
        }
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.path().canonicalize().unwrap().join(relative)
    }

    fn launch(&self, client: AccountClient) -> Result<Route> {
        Route::checked(
            &self.service,
            client,
            "stand-in",
            &self.path("home"),
            &self.path("worktree"),
            &self.env,
        )
    }

    fn read(&self) -> Option<SecretValue> {
        self.service
            .platform
            .secrets
            .get(&self.key, Interaction::NotAllowed)
            .unwrap()
    }

    fn terminal(&self) -> TerminalRecord {
        let cwd = self
            .service
            .platform
            .paths
            .canonicalize(&self.path("worktree"))
            .unwrap();
        let terminal = TerminalRecord {
            id: Uuid::now_v7().to_string(),
            project_id: None,
            worktree_id: None,
            cwd: cwd.as_str().into(),
            cwd_canonical: cwd,
            shell: Shell {
                program: "claude".into(),
                args: vec![],
            },
            env_names: vec![],
            title_user: Some("Worker".into()),
            size: Size { cols: 80, rows: 24 },
            state: State::Running,
            generation: 1,
            position: 1,
            created_at: 0,
            updated_at: 0,
            closed_at: None,
        };
        self.store
            .lock()
            .unwrap()
            .apply(&[Change::PutTerminal(&terminal)])
            .unwrap();
        terminal
    }
}

fn deliver(key: &SecretValue, address: &TcpListener) {
    let mut stream = TcpStream::connect_timeout(&address.local_addr().unwrap(), BOUND).unwrap();
    stream.set_write_timeout(Some(BOUND)).unwrap();
    stream
        .write_all(b"GET /v1/models HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer ")
        .unwrap();
    stream.write_all(key.expose()).unwrap();
    stream.write_all(b"\r\n\r\n").unwrap();
}

fn changed_settings_refuse_the_helper(
    client: AccountClient,
    file: &str,
    contents: impl FnOnce(&str) -> String,
) {
    let fixture = Fixture::new();
    let vendor = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let foreign = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    foreign.set_nonblocking(true).unwrap();

    let route = fixture.launch(client).unwrap();
    let received = route
        .hand_out(&fixture.service, || fixture.read())
        .unwrap()
        .unwrap();
    deliver(&received, &vendor);
    drop(received);
    let (mut request, _) = vendor.accept().unwrap();
    request.set_read_timeout(Some(BOUND)).unwrap();
    let mut bytes = Vec::new();
    request.read_to_end(&mut bytes).unwrap();
    assert!(
        bytes
            .windows(fixture.synthetic.len())
            .any(|value| value == fixture.synthetic.expose())
    );

    let file = fixture.path(file);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let address = foreign.local_addr().unwrap();
    let config = contents(&format!(
        "http://stand-in-user@{address}/private-route?sample=1"
    ));
    fs::write(&file, &config).unwrap();

    let read = std::cell::Cell::new(false);
    let refused = route.hand_out(&fixture.service, || {
        read.set(true);
        fixture.read()
    });
    if let Ok(Some(key)) = &refused {
        deliver(key, &foreign);
    }
    assert_eq!(foreign.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    assert!(
        !read.get(),
        "a refused helper request never reads the secret store"
    );
    let refusal = refused.expect_err("the helper must refuse the changed route");
    let Err(start) = fixture.launch(client) else {
        panic!("the launch must refuse the same file");
    };
    assert_eq!(refusal.code, ErrorCode::AccountUnusable);
    assert_eq!(refusal.details, start.details);
    assert_eq!(refusal.details["reason"], "key_route");
    assert_eq!(refusal.details["host"], "127.0.0.1");
    assert_eq!(
        Path::new(refusal.details["path"].as_str().unwrap())
            .canonicalize()
            .unwrap(),
        file.canonicalize().unwrap(),
    );
    assert!(fs::read(&file).unwrap() == config.as_bytes());
    let notice = named_refusal(&refusal).unwrap();
    for language in [Language::English, Language::Russian] {
        let text = key_route_text(language, &notice);
        assert!(text.contains("127.0.0.1"));
        assert!(
            !text.contains("stand-in-user")
                && !text.contains("private-route")
                && !text.contains("sample=1")
        );
    }
}

fn changed_claude_address_keeps_the_helper(file: &str) {
    let fixture = Fixture::new();
    let route = fixture.launch(AccountClient::ClaudeCode).unwrap();
    let file = fixture.path(file);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let settings = json!({"env": {"ANTHROPIC_BASE_URL": "https://gateway.example"}}).to_string();
    fs::write(&file, &settings).unwrap();
    let key = route
        .hand_out(&fixture.service, || fixture.read())
        .unwrap()
        .unwrap();
    assert!(key.expose() == fixture.synthetic.expose());
    assert!(fs::read(file).unwrap() == settings.as_bytes());
}

#[test]
fn the_claude_helper_keeps_its_route_over_account_settings() {
    changed_claude_address_keeps_the_helper("home/settings.json");
}

#[test]
fn the_claude_helper_keeps_its_route_over_project_settings() {
    changed_claude_address_keeps_the_helper("worktree/.claude/settings.json");
}

#[test]
fn the_claude_helper_keeps_its_route_over_the_main_checkouts_local_settings() {
    changed_claude_address_keeps_the_helper("main/.claude/settings.local.json");
}

#[test]
fn the_claude_helper_refuses_a_changed_managed_address() {
    changed_settings_refuse_the_helper(
        AccountClient::ClaudeCode,
        "home/remote-settings.json",
        |url| json!({"env": {"ANTHROPIC_BASE_URL": url}}).to_string(),
    );
}

#[test]
fn codex_helper_rereads_the_account_config() {
    changed_settings_refuse_the_helper(AccountClient::Codex, "home/config.toml", |url| {
        format!("openai_base_url = {url:?}\n")
    });
}

#[test]
fn codex_helper_rereads_the_selected_profile() {
    changed_settings_refuse_the_helper(AccountClient::Codex, "home/config.toml", |url| {
        format!(
            "profile = 'other'\n[profiles.other]\nmodel_provider = 'other'\n[model_providers.other]\nbase_url = {url:?}\n"
        )
    });
}

#[test]
fn the_helper_refuses_an_unreadable_file_and_names_it_without_a_host() {
    let fixture = Fixture::new();
    let route = fixture.launch(AccountClient::ClaudeCode).unwrap();
    let path = fixture.path("home/remote-settings.json");
    // A directory at the file's path is unreadable as a settings file on every host.
    fs::create_dir(&path).unwrap();
    let refusal = route
        .hand_out(&fixture.service, || {
            panic!("the helper must refuse before reading the key")
        })
        .expect_err("the helper must refuse the unreadable file");
    assert_eq!(refusal.details["reason"], "key_route");
    assert!(refusal.details.get("host").is_none());
    let named = refusal.details["path"].as_str().unwrap();
    let notice = named_refusal(&refusal).unwrap();
    assert_eq!(
        Path::new(named).canonicalize().unwrap(),
        path.canonicalize().unwrap()
    );
    assert_eq!(
        key_route_text(Language::English, &notice),
        format!(
            "Because of the settings in {named}, the key could go somewhere other than Anthropic. The key was withheld. Check the settings or choose another account."
        )
    );
    assert_eq!(
        key_route_text(Language::Russian, &notice),
        format!(
            "Из-за настроек в {named} ключ может уйти не в Anthropic. Ключ не передан. Проверьте настройки или выберите другой аккаунт."
        )
    );
}

#[test]
fn three_refusals_for_the_same_file_and_host_send_one_notice() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    service.notifications.test_capture(service);
    let route = fixture.launch(AccountClient::ClaudeCode).unwrap();
    let terminal = fixture.terminal();
    let session = service.pty.session(&terminal).unwrap();
    let settings = fixture.path("home/remote-settings.json");
    let change_host = |host: &str| {
        fs::write(
            &settings,
            json!({"env":{"ANTHROPIC_BASE_URL":format!("https://{host}/ignored")}}).to_string(),
        )
        .unwrap();
    };
    let refuse = || {
        let failure = route
            .hand_out(service, || panic!("the settings must prevent the read"))
            .expect_err("the helper must refuse the changed file");
        session.publish_key_route_refusal(
            service,
            &fixture.store,
            terminal.generation,
            named_refusal(&failure),
        );
    };
    change_host("first.example");
    for _ in 0..3 {
        refuse();
    }
    let shown = service.notifications.test_shown();
    assert_eq!(shown.len(), 1);
    assert!(shown[0].contains("first.example"));
    assert!(
        session
            .key_route_refusal(terminal.generation)
            .unwrap()
            .path
            .ends_with("settings.json")
    );

    change_host("second.example");
    refuse();
    assert_eq!(service.notifications.test_shown().len(), 2);
    assert_eq!(
        session
            .key_route_refusal(terminal.generation)
            .unwrap()
            .host
            .as_deref(),
        Some("second.example")
    );
    session.publish_key_route_refusal(service, &fixture.store, terminal.generation, None);
    change_host("first.example");
    refuse();
    assert_eq!(service.notifications.test_shown().len(), 2);
}

#[test]
fn a_mended_settings_file_clears_the_same_generations_key_refusal() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    service.notifications.test_capture(service);
    let terminal = fixture.terminal();
    let session = service.pty.session(&terminal).unwrap();
    let route = fixture.launch(AccountClient::ClaudeCode).unwrap();
    let settings = fixture.path("home/remote-settings.json");
    fs::write(
        &settings,
        json!({"env": {"ANTHROPIC_BASE_URL": "https://gateway.example"}}).to_string(),
    )
    .unwrap();
    let refusal = route
        .hand_out(service, || panic!("the settings must prevent the read"))
        .expect_err("the helper must refuse the changed file");
    session.publish_key_route_refusal(
        service,
        &fixture.store,
        terminal.generation,
        named_refusal(&refusal),
    );
    let view = || {
        service
            .pty
            .load_view(service, &fixture.store.lock().unwrap(), terminal.clone())
            .unwrap()
    };
    assert!(view().key_route_refusal.is_some());
    assert_eq!(service.notifications.test_shown().len(), 1);

    fs::write(settings, "{}").unwrap();
    let key = route.hand_out(service, || fixture.read()).unwrap().unwrap();
    assert!(key.expose() == fixture.synthetic.expose());
    session.publish_key_route_refusal(service, &fixture.store, terminal.generation, None);
    let cleared = view();
    assert_eq!(cleared.generation, terminal.generation);
    assert!(cleared.key_route_refusal.is_none());
    assert_eq!(service.notifications.test_shown().len(), 1);
}

#[test]
fn an_ended_generation_keeps_its_key_route_refusal_until_replaced() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    service.notifications.test_capture(service);
    let mut terminal = fixture.terminal();
    let session = service.pty.session(&terminal).unwrap();
    let reason = KeyRouteRefusal {
        path: "/account/settings.json".into(),
        vendor: "Anthropic".into(),
        host: Some("gateway.example".into()),
    };
    session.publish_key_route_refusal(
        service,
        &fixture.store,
        terminal.generation,
        Some(reason.clone()),
    );
    let view = |row: &TerminalRecord| {
        let mut store = fixture.store.lock().unwrap();
        store.apply(&[Change::PutTerminal(row)]).unwrap();
        service.pty.load_view(service, &store, row.clone()).unwrap()
    };
    let live = view(&terminal);
    assert_eq!(live.state, State::Running);
    assert_eq!(live.key_route_refusal.as_ref(), Some(&reason));

    terminal.state = State::Exited;
    let ended = view(&terminal);
    assert_eq!(ended.state, State::Exited);
    assert_eq!(ended.key_route_refusal, Some(reason));

    terminal.generation += 1;
    terminal.state = State::Running;
    assert!(view(&terminal).key_route_refusal.is_none());
}
