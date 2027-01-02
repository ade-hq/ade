//! What a refusal names: the file or the variable and its kind, and nothing that is written there.

use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use ade_platform::{
    HostOs,
    fake::{FakeConfig, platform},
    host_os,
};
use serde_json::json;

use super::*;
use crate::homes::fs::{Entry, Meta};

/// One answer of a file: with the token of a subscription as another payer, or without it.
fn claude_config(fs: &dyn HomeFs, root: &Path, file: &str, token: bool) -> Shown {
    let says = claude_file(fs, root, file, ClaudeSettingsUse::Existing);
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

fn refresh_launch(
    client: AccountClient,
    root: &Path,
) -> (crate::claude::LaunchPlan, std::path::PathBuf) {
    use crate::{
        claude::{LaunchAccount, LaunchPlan, LaunchRequest},
        wire::accounts::{AccountKind, ResolvedBy},
    };

    let claude = client == AccountClient::ClaudeCode;
    let account = LaunchAccount {
        account_id: "fixture".into(),
        resolved_by: ResolvedBy::Explicit,
        kind: AccountKind::ApiKey,
        program: root.join(client.storage_name()),
        home: Some(root.into()),
        client_version: Some(if claude { "2.1.345" } else { "0.180.0" }.into()),
    };
    let forwarder = root.join("ade-core");
    let request = LaunchRequest {
        terminal_id: "terminal",
        role_id: "role",
        generation: 1,
        cwd: root,
        owner_home: root,
        account: &account,
        resume: None,
        model: None,
        effort: None,
        prompt: None,
        title: "Agent",
        forwarder: &forwarder,
        generation_dir: root,
    };
    let env = Environment::new();
    let plan = if claude {
        LaunchPlan::build(request, env, 1_797_000_000_000)
    } else {
        LaunchPlan::build_codex(request, env, 1_797_000_000_000)
    }
    .unwrap();
    (plan, forwarder)
}

#[test]
fn linked_claude_launch_refreshes_its_helper_after_sixty_seconds() {
    let root = tempfile::tempdir().unwrap();
    let (mut plan, forwarder) = refresh_launch(AccountClient::ClaudeCode, root.path());
    let name = OsStr::new("CLAUDE_CODE_API_KEY_HELPER_TTL_MS");
    assert_eq!(plan.spec.env.get(name), None);
    plan.install_account_key_helper(&forwarder).unwrap();
    assert_eq!(plan.spec.env.get(name), Some(OsStr::new("60000")));
    assert_eq!(
        plan.settings.as_ref().unwrap()["env"]["CLAUDE_CODE_API_KEY_HELPER_TTL_MS"],
        "60000"
    );
}

#[test]
fn linked_codex_launch_refreshes_its_helper_after_sixty_seconds() {
    let root = tempfile::tempdir().unwrap();
    let (mut plan, forwarder) = refresh_launch(AccountClient::Codex, root.path());
    plan.install_codex_account_key_helper(&forwarder).unwrap();
    let provider = plan
        .spec
        .args
        .iter()
        .filter_map(|arg| arg.to_str())
        .find(|arg| arg.starts_with("model_providers.adehq_key="))
        .unwrap()
        .parse::<toml::Table>()
        .unwrap();
    assert_eq!(
        provider["model_providers"]["adehq_key"]["auth"]
            .as_table()
            .and_then(|auth| auth.get("refresh_interval_ms"))
            .and_then(toml::Value::as_integer),
        Some(60_000)
    );
}

#[test]
fn only_linked_key_launches_pin_vendor_search_and_claude_experimental_betas() {
    use crate::{
        claude::{LaunchAccount, LaunchPlan, LaunchRequest},
        wire::accounts::{AccountKind, ResolvedBy},
    };

    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let forwarder = root.join("ade-core");
    let beta = "CLAUDE_CODE_DISABLE_EXPERIMENTAL_BETAS";
    for (client, version) in [
        (AccountClient::ClaudeCode, "2.1.345"),
        (AccountClient::ClaudeCode, "2.1.358"),
        (AccountClient::Codex, "0.178.0"),
        (AccountClient::Codex, "0.180.0"),
    ] {
        let claude = client == AccountClient::ClaudeCode;
        let fixed_args = if claude {
            ["--disallowedTools", "WebSearch"]
        } else {
            ["-c", r#"web_search="disabled""#]
        };
        for linked in [false, true] {
            let account = LaunchAccount {
                account_id: "fixture".into(),
                resolved_by: ResolvedBy::Explicit,
                kind: if linked {
                    AccountKind::ApiKey
                } else {
                    AccountKind::Subscription
                },
                program: root.join(client.storage_name()),
                home: Some(root.into()),
                client_version: Some(version.into()),
            };
            let request = LaunchRequest {
                terminal_id: "terminal",
                role_id: "role",
                generation: 1,
                cwd: root,
                owner_home: root,
                account: &account,
                resume: None,
                model: None,
                effort: None,
                prompt: None,
                title: "Agent",
                forwarder: &forwarder,
                generation_dir: root,
            };
            let env = Environment::new();
            let mut plan = if claude {
                LaunchPlan::build(request, env, 1_797_000_000_000)
            } else {
                LaunchPlan::build_codex(request, env, 1_797_000_000_000)
            }
            .unwrap();
            if linked {
                if claude {
                    plan.install_account_key_helper(&forwarder).unwrap();
                } else {
                    plan.install_codex_account_key_helper(&forwarder).unwrap();
                }
            }
            assert_eq!(
                plan.spec.args.windows(2).any(|pair| {
                    pair[0] == OsStr::new(fixed_args[0]) && pair[1] == OsStr::new(fixed_args[1])
                }),
                linked,
                "{version}"
            );
            assert_eq!(
                plan.recorded["args"]
                    .as_array()
                    .unwrap()
                    .windows(2)
                    .any(|pair| { pair[0] == fixed_args[0] && pair[1] == fixed_args[1] }),
                linked,
                "{version}"
            );
            if claude {
                let settings = plan.settings.as_ref().unwrap();
                assert_eq!(
                    plan.spec.env.get(OsStr::new(beta)),
                    linked.then_some(OsStr::new("1"))
                );
                assert_eq!(settings["env"][beta].as_str(), linked.then_some("1"));
                assert_eq!(
                    settings["permissions"]["deny"]
                        .as_array()
                        .is_some_and(|rules| rules.iter().any(|rule| rule == "WebSearch")),
                    linked
                );
            }
        }
    }
}

#[test]
fn owned_key_launches_strip_shell_routes_and_record_the_remaining_names() {
    use crate::{
        claude::{LaunchAccount, LaunchPlan, LaunchRequest},
        wire::accounts::{AccountKind, ResolvedBy},
    };

    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    for (client, names) in [
        (
            AccountClient::ClaudeCode,
            claude_names().collect::<Vec<_>>(),
        ),
        (
            AccountClient::Codex,
            CODEX_ROUTE
                .iter()
                .chain(CODEX_OWNED_OVERRIDES)
                .copied()
                .collect(),
        ),
    ] {
        let account = LaunchAccount {
            account_id: "fixture".into(),
            resolved_by: ResolvedBy::Explicit,
            kind: AccountKind::ApiKey,
            program: root.join(client.storage_name()),
            home: Some(root.to_path_buf()),
            client_version: Some(
                if client == AccountClient::ClaudeCode {
                    "2.1.341"
                } else {
                    "0.180.0"
                }
                .into(),
            ),
        };
        let forwarder = root.join("ade-core");
        let request = LaunchRequest {
            terminal_id: "terminal",
            role_id: "role",
            generation: 1,
            cwd: root,
            owner_home: root,
            account: &account,
            resume: None,
            model: None,
            effort: None,
            prompt: None,
            title: "Agent",
            forwarder: &forwarder,
            generation_dir: root,
        };
        let mut env = Environment::new();
        env.set("ADE_TEST_UNRELATED", VALUE);
        let mut plan = match client {
            AccountClient::ClaudeCode => LaunchPlan::build(request, env, 1_797_000_000_000),
            _ => LaunchPlan::build_codex(request, env, 1_797_000_000_000),
        }
        .unwrap();
        for name in &names {
            plan.spec.env.set(*name, VALUE);
        }
        // The record must follow the environment actually passed to the process.
        plan.recorded["env_names"] = json!(
            plan.spec
                .env
                .names()
                .map(OsStr::to_string_lossy)
                .collect::<Vec<_>>()
        );
        match client {
            AccountClient::ClaudeCode => plan.install_account_key_helper(&forwarder),
            _ => plan.install_codex_account_key_helper(&forwarder),
        }
        .unwrap();
        for name in names {
            assert!(plan.spec.env.get(OsStr::new(name)).is_none(), "{name}");
            assert!(
                !plan.recorded["env_names"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(name))
            );
        }
        assert!(
            plan.spec
                .env
                .get(OsStr::new("ADE_TEST_UNRELATED"))
                .is_some()
        );
    }
}

fn owned_key_refuses_file(client: AccountClient, file: &str, content: impl FnOnce(&str) -> String) {
    let files = Files::new();
    let home = files.path("home");
    let cwd = files.path("worktree");
    let checkout = files.path("main");
    let admin = checkout.join(".git/worktrees/worktree");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir_all(&admin).unwrap();
    fs::write(checkout.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(admin.join("commondir"), "../..\n").unwrap();
    fs::write(cwd.join(".git"), format!("gitdir: {}\n", admin.display())).unwrap();

    let vendor = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    vendor.set_nonblocking(true).unwrap();
    let url = format!("http://{}", vendor.local_addr().unwrap());
    let config = content(&url);
    let path = files.path(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, &config).unwrap();

    let shown = owned_key_settings(&files.fs, client, &home, &cwd, &Environment::new(), &[]);
    let Err(NoPlan::Named(named, host)) = shown else {
        panic!("owned key launch should refuse the settings file");
    };
    assert_eq!(host.as_deref(), Some("127.0.0.1"));
    assert_eq!(
        Path::new(named.path.as_deref().unwrap())
            .canonicalize()
            .unwrap(),
        path.canonicalize().unwrap(),
    );
    assert!(fs::read(&path).unwrap() == config.as_bytes());
    assert_eq!(vendor.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

fn claude_key_accepts_a_pinned_address(file: &str) {
    let files = Files::new();
    let root = files.root.path();
    let home = files.path("home");
    let cwd = files.path("worktree");
    let checkout = files.path("main");
    let admin = checkout.join(".git/worktrees/worktree");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir_all(&admin).unwrap();
    fs::write(checkout.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    fs::write(admin.join("commondir"), "../..\n").unwrap();
    fs::write(cwd.join(".git"), format!("gitdir: {}\n", admin.display())).unwrap();

    let settings = files.path(file);
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let config = with(CLAUDE_ADDRESS);
    fs::write(&settings, &config).unwrap();
    let mut env = Environment::new();
    env.set("ProgramFiles", root.join("ProgramFiles"));
    assert_eq!(
        owned_key_settings(&files.fs, AccountClient::ClaudeCode, &home, &cwd, &env, &[]),
        Ok(()),
    );
    assert!(fs::read(settings).unwrap() == config.as_bytes());
}

#[test]
fn a_claude_key_uses_the_pin_over_its_account_settings() {
    claude_key_accepts_a_pinned_address("home/settings.json");
}

#[test]
fn a_claude_key_uses_the_pin_over_its_project_settings() {
    claude_key_accepts_a_pinned_address("worktree/.claude/settings.json");
}

#[test]
fn a_claude_key_uses_the_pin_over_the_main_checkouts_local_settings() {
    claude_key_accepts_a_pinned_address("main/.claude/settings.local.json");
}

#[test]
fn an_owned_claude_key_ignores_only_the_personal_overrides_the_pin_covers() {
    let files = Files::new();
    let root = files.root.path();
    let config = files.path("settings.json");
    // Independently name the settings the CLI must receive in the pinned fixture.
    for (name, expected) in [
        (CLAUDE_ADDRESS, "https://api.anthropic.com"),
        ("ANTHROPIC_AUTH_TOKEN", ""),
        ("ANTHROPIC_API_KEY", ""),
        ("CLAUDE_CODE_OAUTH_TOKEN", ""),
        ("CLAUDE_CODE_USE_BEDROCK", ""),
        ("CLAUDE_CODE_USE_VERTEX", ""),
        ("CLAUDE_CODE_USE_FOUNDRY", ""),
        ("CLAUDE_CODE_USE_MANTLE", ""),
        ("CLAUDE_CODE_USE_ANTHROPIC_AWS", ""),
        ("CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD", ""),
    ] {
        assert!(claude_owned_key_pin().any(|pair| pair == (name, expected)));
        fs::write(&config, with(name)).unwrap();
        assert_eq!(
            claude_file(
                &files.fs,
                root,
                "settings.json",
                ClaudeSettingsUse::OwnedKeyPersonal
            )
            .any,
            Ok(()),
            "{name}",
        );
    }
    for name in [
        "ANTHROPIC_CUSTOM_HEADERS",
        "CLAUDE_CODE_SKIP_BEDROCK_AUTH",
        "CLAUDE_CODE_SKIP_VERTEX_AUTH",
        "CLAUDE_CODE_SKIP_FOUNDRY_AUTH",
        "ANTHROPIC_PROFILE",
        "ANTHROPIC_FEDERATION_RULE_ID",
        "ANTHROPIC_CONFIG_DIR",
    ] {
        fs::write(&config, with(name)).unwrap();
        files.names(
            claude_file(
                &files.fs,
                root,
                "settings.json",
                ClaudeSettingsUse::OwnedKeyPersonal,
            )
            .any,
            "settings.json",
            Kind::Way,
        );
    }
}

#[test]
fn a_codex_key_refuses_the_address_in_its_config_file() {
    owned_key_refuses_file(AccountClient::Codex, "home/config.toml", |url| {
        format!("openai_base_url = {url:?}\n")
    });
}

#[test]
fn a_codex_key_refuses_the_address_in_the_selected_profile() {
    owned_key_refuses_file(AccountClient::Codex, "home/config.toml", |url| {
        format!(
            "profile = 'other'\n[profiles.other]\nmodel_provider = 'other'\n[model_providers.other]\nbase_url = {url:?}\n"
        )
    });
}

fn owned_codex_include_refuses(project: bool) {
    let files = Files::new();
    let home = files.path("home");
    let cwd = files.path("project");
    let config = if project {
        cwd.join(".codex/config.toml")
    } else {
        home.join("config.toml")
    };
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    let vendor = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    vendor.set_nonblocking(true).unwrap();
    fs::write(&config, "include = ['route.toml']\n").unwrap();
    fs::write(
        config.with_file_name("route.toml"),
        format!(
            "openai_base_url = 'http://{}'\n",
            vendor.local_addr().unwrap()
        ),
    )
    .unwrap();

    assert_eq!(
        owned_key_settings(
            &files.fs,
            AccountClient::Codex,
            &home,
            &cwd,
            &Environment::new(),
            &[]
        ),
        Err(in_file(Kind::Way, &config)),
    );
    assert_eq!(vendor.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[test]
fn an_owned_codex_key_refuses_an_include_in_the_account() {
    owned_codex_include_refuses(false);
}

#[test]
fn an_owned_codex_key_refuses_an_include_in_the_project() {
    owned_codex_include_refuses(true);
}

fn owned_codex_home_policy_refuses(file: &str, os: HostOs) {
    let files = Files::new();
    let home = files.root.path();
    let path = home.join(file);
    fs::write(&path, "{}\n").unwrap();
    let layers = codex_home_layers(home, os).unwrap();
    assert!(layers.contains(&path));
    assert_eq!(
        first_of(
            layers
                .iter()
                .map(|path| opaque_policy_layer(&files.fs, path))
        ),
        Err(in_file(Kind::Unreadable, &path)),
    );
}

#[test]
fn an_owned_codex_key_refuses_the_cloud_policy_cache() {
    owned_codex_home_policy_refuses("cloud-config-bundle-cache.json", HostOs::Linux);
}

#[test]
fn an_owned_codex_key_refuses_a_cloud_policy_bundle() {
    owned_codex_home_policy_refuses("managed-config-example.json", HostOs::Linux);
}

#[test]
fn an_owned_codex_key_refuses_windows_home_managed_config() {
    owned_codex_home_policy_refuses("managed_config.toml", HostOs::Windows);
}

fn owned_key_refuses_macos_preferences(client: AccountClient, relative: &[&str]) {
    use crate::agents::policy_files::codex_preferences;

    let files = Files::new();
    let user = Some(OsStr::new("fixture"));
    let layers = match client {
        AccountClient::ClaudeCode => claude_preferences(HostOs::Macos, user),
        AccountClient::Codex => codex_preferences(HostOs::Macos, user),
        _ => unreachable!(),
    }
    .into_iter()
    .map(|path| files.root.path().join(path.strip_prefix("/").unwrap()))
    .collect::<Vec<_>>();
    let path = relative
        .iter()
        .fold(files.path("Library/Managed Preferences"), |path, part| {
            path.join(part)
        });
    assert!(layers.contains(&path));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, "<plist/>").unwrap();
    let root = files.root.path();
    let mut env = Environment::new();
    env.set("ProgramFiles", root.join("ProgramFiles"));
    assert_eq!(
        owned_key_settings(&files.fs, client, root, root, &env, &layers),
        Err(in_file(Kind::Unreadable, &path)),
    );
}

#[test]
fn an_owned_claude_key_names_settings_with_a_policy_helper() {
    let files = Files::new();
    let root = files.root.path();
    let config = root.join("remote-settings.json");
    fs::write(
        &config,
        json!({"policyHelper": {"path": VALUE}}).to_string(),
    )
    .unwrap();
    let mut env = Environment::new();
    env.set("ProgramFiles", root.join("ProgramFiles"));
    assert_eq!(
        owned_key_settings(&files.fs, AccountClient::ClaudeCode, root, root, &env, &[]),
        Err(in_file(Kind::Way, &config)),
    );
}

#[test]
fn a_claude_subscription_still_accepts_settings_with_a_policy_helper() {
    let files = Files::new();
    let settings = json!({"policyHelper": {"path": VALUE}}).to_string();
    assert_eq!(files.claude(&settings, false), Ok(()));
    assert_eq!(files.claude(&settings, true), Ok(()));
}

#[test]
fn an_empty_policy_user_falls_back_to_login_name_then_home() {
    let mut env = Environment::new();
    env.set("USER", "");
    env.set("LOGNAME", "login-user");
    env.set("HOME", "fixture/home-user");
    assert_eq!(policy_user(&env), Some(OsStr::new("login-user")));
    env.set("LOGNAME", "");
    assert_eq!(policy_user(&env), Some(OsStr::new("home-user")));
}

#[test]
fn an_owned_codex_key_refuses_user_managed_preferences() {
    owned_key_refuses_macos_preferences(
        AccountClient::Codex,
        &["fixture", "com.openai.codex.plist"],
    );
}

#[test]
fn an_owned_claude_key_refuses_machine_managed_preferences() {
    owned_key_refuses_macos_preferences(
        AccountClient::ClaudeCode,
        &["com.anthropic.claudecode.plist"],
    );
}

#[test]
fn an_owned_claude_key_refuses_user_managed_preferences() {
    owned_key_refuses_macos_preferences(
        AccountClient::ClaudeCode,
        &["fixture", "com.anthropic.claudecode.plist"],
    );
}

#[test]
fn an_owned_claude_key_names_a_windows_policy() {
    let path = Path::new(r"SOFTWARE\Policies\ClaudeCode");
    assert_eq!(
        owned_key_registry_layer(Some(path)),
        Err(in_file(Kind::Unreadable, path))
    );
}

#[test]
fn an_owned_key_route_reports_only_the_address_host() {
    let files = Files::new();
    let address = concat!(
        "https://fixture-login:fixture-password",
        "@",
        "elsewhere.invalid:9443/private?extra=one#two",
    );
    let shown = files.claude(json!({"env": {CLAUDE_ADDRESS: address}}).to_string(), false);
    let refusal = owned_key_route_error(AccountClient::ClaudeCode, "account", shown.unwrap_err());
    assert_eq!(refusal.code, ErrorCode::AccountUnusable);
    assert_eq!(
        json!(refusal.details),
        json!({
            "account_id": "account",
            "reason": "key_route",
            "path": files.path("settings.json"),
            "host": "elsewhere.invalid",
            "vendor": "Anthropic"
        })
    );
    let response = serde_json::to_string(&refusal).unwrap();
    for excluded in [
        "fixture-login",
        "fixture-password",
        "9443",
        "/private",
        "extra=one",
        "#two",
    ] {
        assert!(!response.contains(excluded));
    }
}

#[test]
fn an_owned_key_route_omits_the_host_of_an_unreadable_address() {
    let files = Files::new();
    let shown = files.claude(with(CLAUDE_ADDRESS), false);
    let refusal = owned_key_route_error(AccountClient::ClaudeCode, "account", shown.unwrap_err());
    assert_eq!(
        json!(refusal.details),
        json!({
            "account_id": "account",
            "reason": "key_route",
            "path": files.path("settings.json"),
            "vendor": "Anthropic"
        })
    );
    assert!(!serde_json::to_string(&refusal).unwrap().contains(VALUE));
}

#[test]
fn a_claude_owned_key_route_refuses_an_override_to_its_own_vendor_without_naming_the_host() {
    let files = Files::new();
    let shown = files.claude(
        json!({"env": {CLAUDE_ADDRESS: "https://api.anthropic.com"}}).to_string(),
        false,
    );
    let refusal = owned_key_route_error(AccountClient::ClaudeCode, "account", shown.unwrap_err());
    assert_eq!(refusal.code, ErrorCode::AccountUnusable);
    assert_eq!(refusal.details["vendor"], json!("Anthropic"));
    assert!(!refusal.details.contains_key("host"));
}

#[test]
fn a_codex_owned_key_route_refuses_overrides_to_its_own_vendor_without_naming_the_host() {
    let files = Files::new();
    let cwd = files.path("checkout");
    fs::create_dir(&cwd).unwrap();
    for config in [
        "openai_base_url = 'https://api.openai.com/v1'\n",
        "model_provider = 'other'\n[model_providers.other]\nbase_url = 'https://api.openai.com/v1'\n",
    ] {
        fs::write(files.path("config.toml"), config).unwrap();
        let shown = owned_key_settings(
            &files.fs,
            AccountClient::Codex,
            files.root.path(),
            &cwd,
            &Environment::new(),
            &[],
        );
        let refusal = owned_key_route_error(AccountClient::Codex, "account", shown.unwrap_err());
        assert_eq!(refusal.code, ErrorCode::AccountUnusable);
        assert_eq!(refusal.details["vendor"], json!("OpenAI"));
        assert!(!refusal.details.contains_key("host"));
    }
}

#[test]
fn an_owned_key_route_names_the_config_when_another_provider_has_no_address() {
    let files = Files::new();
    fs::write(files.path("config.toml"), "model_provider = 'other'\n").unwrap();
    let cwd = files.path("checkout");
    fs::create_dir(&cwd).unwrap();
    let shown = owned_key_settings(
        &files.fs,
        AccountClient::Codex,
        files.root.path(),
        &cwd,
        &Environment::new(),
        &[],
    );
    let refusal = owned_key_route_error(AccountClient::Codex, "account", shown.unwrap_err());
    assert_eq!(
        json!(refusal.details),
        json!({
            "account_id": "account",
            "reason": "key_route",
            "path": files.path("config.toml"),
            "vendor": "OpenAI"
        })
    );
}

#[test]
fn an_owned_key_route_names_the_environment_variable_in_place_of_a_file() {
    let mut env = Environment::new();
    env.set("OPENAI_BASE_URL", "https://elsewhere.invalid");
    let shown = first_of(codex_environment(&env, CODEX_OWNED_OVERRIDES));
    let refusal = owned_key_route_error(AccountClient::Codex, "account", shown.unwrap_err());
    assert_eq!(
        json!(refusal.details),
        json!({
            "account_id": "account",
            "reason": "key_route",
            "path": "OPENAI_BASE_URL",
            "host": "elsewhere.invalid",
            "vendor": "OpenAI"
        })
    );
}

#[test]
fn a_codex_owned_key_route_refuses_shell_overrides_left_after_sanitizing() {
    let files = Files::new();
    let root = files.root.path();
    for name in ["OPENAI_API_KEY", "CODEX_PROFILE", "CODEX_CONFIG"] {
        let mut env = Environment::new();
        env.set(name, VALUE);
        assert_eq!(
            owned_key_settings(&files.fs, AccountClient::Codex, root, root, &env, &[]),
            Err(in_environment(Kind::Way, name)),
        );
        owned_key_environment(AccountClient::Codex, &mut env);
        assert_eq!(
            owned_key_settings(&files.fs, AccountClient::Codex, root, root, &env, &[]),
            Ok(())
        );
    }
}

fn codex_system_layer(file: &str, expected: bool, content: Option<&str>, host: Option<&str>) {
    let files = Files::new();
    let system_root = files.path("system");
    let cwd = files.path("checkout");
    let home = files.path("account");
    fs::create_dir(&cwd).unwrap();
    fs::create_dir(&home).unwrap();
    let mut env = Environment::new();
    env.set("ProgramData", system_root.as_os_str());
    let system = codex_system_layers(&env)
        .into_iter()
        .map(|path| match path.strip_prefix("/") {
            Ok(relative) => system_root.join(relative),
            Err(_) => path,
        })
        .collect::<Vec<_>>();
    let path = system_root.join(file);
    assert_eq!(system.contains(&path), expected, "{path:?} in {system:?}");
    if !expected {
        return;
    }
    fs::create_dir_all(path.parent().unwrap()).unwrap();

    let check = || owned_key_settings(&files.fs, AccountClient::Codex, &home, &cwd, &env, &system);
    assert_eq!(check(), Ok(()));
    let expected = match content {
        Some(content) => {
            fs::write(&path, content).unwrap();
            if path
                .extension()
                .is_some_and(|extension| extension == "toml")
            {
                in_file_with_host(Kind::Way, &path, host.map(str::to_owned))
            } else {
                in_file(Kind::Unreadable, &path)
            }
        }
        None => {
            fs::create_dir(&path).unwrap();
            in_file(Kind::Unreadable, &path)
        }
    };
    assert_eq!(check(), Err(expected));
}

const CODEX_SYSTEM_OTHER_HOST: &str = "openai_base_url = 'https://elsewhere.invalid/test'\n";

fn codex_system_config_file() -> &'static str {
    match host_os() {
        HostOs::Windows => r"OpenAI\Codex\config.toml",
        HostOs::Linux | HostOs::Macos => "etc/codex/config.toml",
    }
}

#[test]
fn an_owned_codex_key_refuses_the_system_config() {
    codex_system_layer(
        codex_system_config_file(),
        true,
        Some(CODEX_SYSTEM_OTHER_HOST),
        Some("elsewhere.invalid"),
    );
}

#[test]
fn an_owned_codex_key_refuses_the_system_managed_config() {
    codex_system_layer(
        "etc/codex/managed_config.toml",
        host_os() != HostOs::Windows,
        Some(CODEX_SYSTEM_OTHER_HOST),
        Some("elsewhere.invalid"),
    );
}

#[test]
fn an_owned_codex_key_refuses_the_system_requirements() {
    codex_system_layer(
        match host_os() {
            HostOs::Windows => r"OpenAI\Codex\requirements.toml",
            HostOs::Linux | HostOs::Macos => "etc/codex/requirements.toml",
        },
        true,
        Some("allowed_approval_policies = ['never']\n"),
        None,
    );
}

#[test]
fn an_owned_codex_key_refuses_the_system_managed_preferences() {
    codex_system_layer(
        "Library/Managed Preferences/com.openai.codex.plist",
        host_os() == HostOs::Macos,
        Some("<?xml version=\"1.0\"?><plist><dict/></plist>"),
        None,
    );
}

#[test]
fn an_owned_codex_key_refuses_an_unreadable_system_config() {
    codex_system_layer(codex_system_config_file(), true, None, None);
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
