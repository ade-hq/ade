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
use crate::{ipc::default_limits, pty::Manager, wire::common::ErrorCode};

const BOUND: Duration = Duration::from_secs(2);

struct Fixture {
    root: tempfile::TempDir,
    service: Service,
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
        let service = Service::new(
            platform,
            guard,
            cwd,
            default_limits(),
            Manager::new(4096, 10, BOUND),
        )
        .unwrap();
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
    let refusal = refused
        .err()
        .expect("the helper must refuse the changed route");
    let start = fixture
        .launch(client)
        .err()
        .expect("the launch must refuse the same file");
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
    for text in [
        refusal_text(Language::English, &refusal.details),
        refusal_text(Language::Russian, &refusal.details),
    ] {
        assert!(text.contains("127.0.0.1"));
        assert!(
            !text.contains("stand-in-user")
                && !text.contains("private-route")
                && !text.contains("sample=1")
        );
    }
}

#[test]
fn claude_helper_rereads_the_account_settings() {
    changed_settings_refuse_the_helper(AccountClient::ClaudeCode, "home/settings.json", |url| {
        json!({"env": {"ANTHROPIC_BASE_URL": url}}).to_string()
    });
}

#[test]
fn claude_helper_rereads_the_project_settings() {
    changed_settings_refuse_the_helper(
        AccountClient::ClaudeCode,
        "worktree/.claude/settings.json",
        |url| json!({"env": {"ANTHROPIC_BASE_URL": url}}).to_string(),
    );
}

#[test]
fn claude_helper_rereads_the_main_checkouts_local_settings() {
    changed_settings_refuse_the_helper(
        AccountClient::ClaudeCode,
        "main/.claude/settings.local.json",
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
    let path = fixture.path("home/settings.json");
    // A directory at the file's path is unreadable as a settings file on every host.
    fs::create_dir(&path).unwrap();
    let refusal = route
        .hand_out(&fixture.service, || {
            panic!("the helper must refuse before reading the key")
        })
        .err()
        .unwrap();
    assert_eq!(refusal.details["reason"], "key_route");
    assert!(refusal.details.get("host").is_none());
    let named = refusal.details["path"].as_str().unwrap();
    assert_eq!(
        Path::new(named).canonicalize().unwrap(),
        path.canonicalize().unwrap()
    );
    assert_eq!(
        refusal_text(Language::English, &refusal.details),
        format!(
            "Because of the settings in {named}, the key could go somewhere other than Anthropic. The key was withheld. Check the settings or choose another account."
        )
    );
    assert_eq!(
        refusal_text(Language::Russian, &refusal.details),
        format!(
            "Из-за настроек в {named} ключ может уйти не в Anthropic. Ключ не передан. Проверьте настройки или выберите другой аккаунт."
        )
    );
}
