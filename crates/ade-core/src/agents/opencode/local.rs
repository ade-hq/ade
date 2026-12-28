//! The person's server is a destination, never an account.

use std::{
    ffi::OsStr,
    path::Path,
    time::{Duration, Instant},
};

use ade_platform::{Environment, HostOs, Interaction, Platform, SecretKey, SecretValue};
use serde_json::{Value, json};
use url::Url;

use super::{CONTENT, isolated_environment, prepare_home};
use crate::{
    agents::claude::{LaunchAccount, LaunchPlan},
    ipc::{error, internal},
    wire::{
        accounts::{AccountKind, InstallPlatform, LocalServerSupport, ResolvedBy},
        agents::{
            AccountClient, LocalDestination, LocalModel, LocalModelsArgs, LocalModelsResult,
            StartArgs,
        },
        common::{Error, ErrorCode},
    },
};

type Failure = Error<ErrorCode>;

const CHECK_TIME: Duration = Duration::from_secs(4);
const PROVIDER: &str = "ade-local";
const VERSIONS: &str = "2.4.1 / 2.5.1";
pub(super) const KEY_ENV: &str = "ADE_OPENCODE_LOCAL_KEY";
// First request through the core on Qwen3.5-0.8B, opencode-real run 51767322777.
// OpenCode 2.4.1 used 6,044 input tokens and 2.5.1 used 5,086. Use the larger
// reading for both pins. This is a measured startup floor, not a window recommendation.
const MINIMUM: u64 = 6044;
const DEFAULT_CONTEXT: u64 = 32000;

pub(crate) fn support(platform: InstallPlatform) -> LocalServerSupport {
    LocalServerSupport {
        platform,
        qualified: matches!(platform, InstallPlatform::Linux),
        versions: VERSIONS.into(),
    }
}

pub(crate) fn available() -> Result<(), Failure> {
    let platform = match ade_platform::host_os() {
        HostOs::Linux => InstallPlatform::Linux,
        HostOs::Macos => InstallPlatform::Macos,
        HostOs::Windows => InstallPlatform::Windows,
    };
    if support(platform).qualified {
        return Ok(());
    }
    Err(error(
        ErrorCode::Unsupported,
        "OpenCode is unavailable on this platform",
        false,
        json!({"what": "local_role", "reason": "local_platform", "platform": platform}),
    ))
}

pub(crate) fn selection() -> Failure {
    error(
        ErrorCode::InvalidArgument,
        "Check the server address and choose a model",
        false,
        json!({"what": "local_role", "reason": "local_selection"}),
    )
}

pub(crate) fn route(model: &str) -> Failure {
    error(
        ErrorCode::Unsupported,
        "OpenCode did not accept the selected model",
        false,
        json!({"what": "local_role", "reason": "local_route", "model": model}),
    )
}

pub(crate) fn validate(args: &StartArgs) -> Result<(), Failure> {
    let Some(local) = &args.local else {
        return Ok(());
    };
    available()?;
    if args.client != Some(AccountClient::OpenCode2)
        || args.account_id.is_some()
        || args.expect_account_id.is_some()
        || args.by_plan
        || args.model.is_some()
        || args.effort.is_some()
        || args.managed == Some(true)
        || args.resume_from_session.is_some()
        || args.resume_past.is_some()
    {
        return Err(selection());
    }
    validate_destination(local)
}

pub(crate) fn validate_destination(local: &LocalDestination) -> Result<(), Failure> {
    address(&local.address)?;
    model(local)?;
    if local.id.is_some() || local.context.is_some() {
        return Err(selection());
    }
    Ok(())
}

/// A key can be replaced without losing the history of this server and model.
pub(crate) fn destination(
    input: &LocalDestination,
    saved: Option<&LocalDestination>,
) -> Result<LocalDestination, Failure> {
    validate_destination(input)?;
    let url = address(&input.address)?;
    let mut selected = input.clone();
    selected.address = base(&url).to_owned();
    selected.id = saved
        .filter(|old| old.model == input.model && address(&old.address).ok().as_ref() == Some(&url))
        .and_then(|old| old.id.clone())
        .or_else(|| Some(uuid::Uuid::now_v7().to_string()));
    Ok(selected)
}

fn base(url: &Url) -> &str {
    url.as_str().trim_end_matches('/')
}

fn address(raw: &str) -> Result<Url, Failure> {
    if raw.is_empty() || raw.len() > 2048 {
        return Err(selection());
    }
    let mut url = if raw.contains("://") {
        Url::parse(raw)
    } else {
        Url::parse(&format!("http://{raw}"))
    }
    .map_err(|_| selection())?;
    if url.host().is_none()
        || !matches!(url.scheme(), "http" | "https")
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
        || raw.contains(['@', '\\', '{', '}'])
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(selection());
    }
    if url.path().ends_with('/') {
        let path = url.path().trim_end_matches('/').to_owned();
        url.set_path(&path);
    }
    if base(&url).len() > 2048 {
        return Err(selection());
    }
    Ok(url)
}

pub(crate) fn model(local: &LocalDestination) -> Result<String, Failure> {
    crate::accounts::model_id(&format!("{PROVIDER}/{}", local.model))
        .filter(|_| !local.model.is_empty())
        .ok_or_else(selection)
}

pub(crate) fn key_error() -> Failure {
    error(
        ErrorCode::Unavailable,
        "Check the server key or unlock the key store",
        false,
        json!({"what":"local_role", "reason":"local_key"}),
    )
}

fn silent() -> Failure {
    error(
        ErrorCode::Unavailable,
        "The model server did not answer",
        true,
        json!({"what":"local_role", "reason":"local_server"}),
    )
}

// A reference from a different server must never send that server's key here.
fn secret_id(url: &Url, id: &str) -> SecretKey {
    SecretKey {
        account: format!("opencode-local:{id}:{url}"),
    }
}

fn read_key(
    platform: &Platform,
    url: &Url,
    id: Option<&str>,
    interaction: Interaction,
) -> Result<Option<SecretValue>, Failure> {
    id.map(|id| {
        platform
            .secrets
            .get(&secret_id(url, id), interaction)
            .map_err(|_| key_error())?
            .ok_or_else(key_error)
    })
    .transpose()
}

fn key_text(secret: &SecretValue) -> Result<&str, Failure> {
    std::str::from_utf8(secret.expose())
        .ok()
        .filter(|value| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_graphic()))
        .ok_or_else(key_error)
}

pub(crate) fn discover(
    platform: &Platform,
    args: &LocalModelsArgs,
) -> Result<LocalModelsResult, Failure> {
    available()?;
    let mut url = address(&args.address)?;
    let secret = match (&args.key, &args.key_id) {
        (Some(_), Some(_)) => return Err(key_error()),
        (Some(key), None) => {
            Some(SecretValue::new(key.as_bytes().to_vec()).map_err(|_| key_error())?)
        }
        (None, id) => read_key(platform, &url, id.as_deref(), Interaction::Allowed)?,
    };
    let original = url.clone();
    let models = discover_models(&mut url, secret.as_ref())?;
    let mut key_id = args.key_id.clone();
    if let Some(secret) = &secret
        && (key_id.is_none() || original != url)
    {
        let id = uuid::Uuid::now_v7().to_string();
        platform
            .secrets
            .set(
                &secret_id(&url, &id),
                "OpenCode model server",
                secret,
                Interaction::Allowed,
            )
            .map_err(|_| key_error())?;
        key_id = Some(id);
    }
    Ok(LocalModelsResult {
        address: (base(&url) != args.address).then(|| base(&url).to_owned()),
        models,
        key_id,
        minimum: MINIMUM,
    })
}

fn discover_models(
    url: &mut Url,
    secret: Option<&SecretValue>,
) -> Result<Option<Vec<LocalModel>>, Failure> {
    let deadline = Instant::now() + CHECK_TIME;
    let models = fetch(url, secret, CHECK_TIME)?;
    // A catalogue at the root, even an empty one, already answered.
    if models.is_some() || url.path() != "/" {
        return Ok(models);
    }
    let mut versioned = url.clone();
    versioned.set_path("/v1");
    if base(&versioned).len() > 2048 {
        return Err(selection());
    }
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .ok_or_else(silent)?;
    let models = fetch(&versioned, secret, remaining)?;
    if models.is_some() {
        *url = versioned;
    }
    Ok(models)
}

fn fetch(
    url: &Url,
    secret: Option<&SecretValue>,
    timeout: Duration,
) -> Result<Option<Vec<LocalModel>>, Failure> {
    let client = super::server::direct_client()
        .timeout(timeout)
        .build()
        .map_err(|_| silent())?;
    let mut request = client.get(format!("{}/models", base(url)));
    let key = secret.map(key_text).transpose()?;
    if let Some(key) = key {
        request = request.bearer_auth(key);
    }
    super::server::runtime()
        .map_err(|_| silent())?
        .block_on(async {
            let reply = request.send().await.map_err(|_| silent())?;
            match reply.status().as_u16() {
                401 | 403 => Err(key_error()),
                404 | 405 | 501 => Ok(None),
                200 => {
                    let body = super::server::decode(reply, 2 * 1024 * 1024)
                        .await
                        .map_err(|_| silent())?;
                    let Some(list) = body["data"].as_array() else {
                        // LM Studio can return HTTP 200 with an error object at /models.
                        return if url.path() == "/" {
                            Ok(None)
                        } else {
                            Err(silent())
                        };
                    };
                    let mut models = Vec::new();
                    for item in list {
                        let id = item["id"]
                            .as_str()
                            .filter(|id| !id.is_empty() && id.len() <= 200)
                            .ok_or_else(silent)?;
                        if key.is_some_and(|key| id.contains(key)) {
                            return Err(key_error());
                        }
                        models.push(LocalModel {
                            id: id.to_owned(),
                            context: item["context_length"]
                                .as_u64()
                                .or_else(|| item["context_window"].as_u64())
                                .or_else(|| item["max_model_len"].as_u64())
                                .or_else(|| item["limit"]["context"].as_u64()),
                            tools: item["capabilities"]["tools"]
                                .as_bool()
                                .or_else(|| item["supports_tools"].as_bool())
                                .or_else(|| item["tools"].as_bool()),
                        });
                    }
                    Ok(Some(models))
                }
                _ => Err(silent()),
            }
        })
}

pub(crate) fn preflight(
    platform: &Platform,
    local: &LocalDestination,
) -> Result<Option<u64>, Failure> {
    let url = address(&local.address)?;
    let secret = read_key(
        platform,
        &url,
        local.key_id.as_deref(),
        Interaction::NotAllowed,
    )?;
    if let Some(secret) = &secret
        && local.model.contains(key_text(secret)?)
    {
        return Err(key_error());
    }
    let bound = crate::accounts::handover_deadline::duration(AccountClient::OpenCode2, CHECK_TIME);
    if bound.is_zero() {
        return Ok(None);
    }
    let Some(models) = fetch(&url, secret.as_ref(), bound)? else {
        return Ok(None);
    };
    admit(&models, &local.model)
}

fn admit(models: &[LocalModel], name: &str) -> Result<Option<u64>, Failure> {
    let model = models
        .iter()
        .find(|model| model.id == name)
        .ok_or_else(|| {
            error(
                ErrorCode::NotFound,
                "The server does not list this model",
                false,
                json!({"what":"local_role","reason":"local_model","model":name}),
            )
        })?;
    if model.tools == Some(false) {
        return Err(error(
            ErrorCode::Unsupported,
            "The model cannot use tools",
            false,
            json!({"what":"local_role","reason":"local_tools","model":name}),
        ));
    }
    if let Some(tokens) = model.context
        && tokens < MINIMUM
    {
        return Err(error(
            ErrorCode::Unsupported,
            "The context is too small for the first request",
            false,
            json!({"what":"local_role","reason":"local_context","model":name,"tokens":tokens,"min":MINIMUM}),
        ));
    }
    Ok(model.context)
}

/// Only the private server needs the upstream credential or the proxy exception.
pub(super) fn private_environment(
    platform: &Platform,
    env: &mut Environment,
    destination: &Value,
) -> Result<(), super::server::Refusal> {
    use super::server::Refusal;
    let local: LocalDestination =
        serde_json::from_value(destination.clone()).map_err(|_| Refusal::Server)?;
    let url = address(&local.address).map_err(|_| Refusal::Server)?;
    let host = url.host_str().ok_or(Refusal::Server)?;
    for name in ["NO_PROXY", "no_proxy"] {
        let mut value = env.get(OsStr::new(name)).unwrap_or_default().to_os_string();
        if !value.is_empty() {
            value.push(",");
        }
        value.push(host);
        env.set(name, value);
    }
    env.remove(OsStr::new(KEY_ENV));
    if let Some(secret) = read_key(
        platform,
        &url,
        local.key_id.as_deref(),
        Interaction::NotAllowed,
    )
    .map_err(|_| Refusal::LocalKey)?
    {
        env.set(KEY_ENV, key_text(&secret).map_err(|_| Refusal::LocalKey)?);
    }
    Ok(())
}

/// An isolated history for this destination, even when the role later changes servers.
pub(crate) fn client(
    platform: &Platform,
    cwd: &Path,
    env: &Environment,
    local: &LocalDestination,
) -> Result<LaunchAccount, Failure> {
    available()?;
    let id = local.id.as_deref().ok_or_else(selection)?;
    let root = platform.paths.dirs().data.join("local-roles");
    let home = root.join(id);
    for dir in [&root, &home] {
        platform
            .paths
            .ensure_private_dir(dir)
            .map_err(|_| internal())?;
    }
    prepare_home(platform, &home).map_err(|_| internal())?;
    let scoped = isolated_environment(env.clone(), &home);
    let (program, version) =
        LaunchAccount::qualified_opencode(platform, cwd, &scoped).map_err(|_| {
            error(
                ErrorCode::Unsupported,
                "Install a supported version of OpenCode",
                false,
                json!({"what": "local_role", "reason": "local_client", "version": VERSIONS}),
            )
        })?;
    Ok(LaunchAccount {
        account_id: String::new(),
        resolved_by: ResolvedBy::Explicit,
        kind: AccountKind::Subscription,
        program,
        home: Some(home),
        client_version: Some(version),
    })
}

pub(crate) fn bind(
    platform: &Platform,
    plan: &mut LaunchPlan,
    local: &LocalDestination,
) -> Result<(), Failure> {
    let name = model(local)?;
    let reported = preflight(platform, local)?;
    let context = reported.unwrap_or(DEFAULT_CONTEXT);
    let mut provider = json!({
        "name": "Your model server",
        "package": "@opencode/ai/providers/openai-compatible",
        "settings": {"baseURL": base(&address(&local.address)?)},
        "models": { (local.model.clone()): {
            "capabilities": {"tools": true, "input": ["text"], "output": ["text"]},
            "limit": {"context": context, "output": 4096.min(context - MINIMUM + 1)}
        }}
    });
    if local.key_id.is_some() {
        provider["env"] = json!([KEY_ENV]);
    }
    let policy = json!([
        {"action": "provider.use", "resource": "*", "effect": "deny"},
        {"action": "provider.use", "resource": PROVIDER, "effect": "allow"}
    ]);
    let settings = plan.settings.as_mut().ok_or_else(internal)?;
    settings["providers"] = json!({(PROVIDER): provider});
    settings["agents"] = json!({"title": {"disabled": true}});
    settings["model"] = json!(name);
    let content = json!({
        "policies": policy, "model": name, "agents": settings["agents"],
        "providers": settings["providers"]
    });
    plan.spec.env.set(CONTENT, content.to_string());
    plan.record_local_model("unknown", &name)
        .map_err(|_| internal())?;
    plan.recorded["local"] = json!(local);
    plan.recorded["local"]["context"] = json!(reported);
    plan.recorded["local_context"] = json!(reported);
    Ok(())
}

/// A merged provider can bring its own models or point at a different URL.
pub(super) fn accepts(
    settings: &Value,
    entries: &[Value],
    models: &[Value],
    selected: &str,
) -> bool {
    let provider = &settings["providers"][PROVIDER];
    let documents = || {
        entries
            .iter()
            .rev()
            .filter(|entry| entry["type"] == "document")
            .map(|entry| &entry["info"])
    };
    let effective = documents()
        .map(|info| &info["providers"][PROVIDER])
        .find(|other| !other.is_null())
        .unwrap_or(provider);
    let title = documents()
        .map(|info| &info["agents"]["title"]["disabled"])
        .find(|value| !value.is_null())
        .unwrap_or(&settings["agents"]["title"]["disabled"]);
    *title == true
        && effective["settings"]["baseURL"] == provider["settings"]["baseURL"]
        && effective["package"] == provider["package"]
        && effective["settings"]["apiKey"].is_null()
        && !models.is_empty()
        && models.iter().all(|value| {
            super::choice::Model::read(value).is_some_and(|model| model.name == selected)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_belongs_to_the_address_and_model_even_after_a_key_change() {
        let mut input = LocalDestination {
            address: "http://nas:11434/v1/".into(),
            model: "work".into(),
            key_id: None,
            id: None,
            context: None,
        };
        let saved = destination(&input, None).unwrap();
        input.address = "http://NAS:11434/v1".into();
        input.key_id = Some(uuid::Uuid::now_v7().to_string());
        assert_eq!(destination(&input, Some(&saved)).unwrap().id, saved.id);
        input.model = "other".into();
        assert_ne!(destination(&input, Some(&saved)).unwrap().id, saved.id);
        input.model.clone_from(&saved.model);
        input.address = "http://nas:11435/v1".into();
        assert_ne!(destination(&input, Some(&saved)).unwrap().id, saved.id);
    }

    #[test]
    fn a_bare_host_or_ip_uses_http() {
        for raw in ["nas:11434", "192.168.1.20:11434"] {
            assert_eq!(base(&address(raw).unwrap()), format!("http://{raw}"));
        }
        assert!(address("user:pass@nas:11434").is_err());
    }

    #[test]
    fn a_server_can_have_a_name_or_address_without_embedded_credentials() {
        for raw in [
            "http://localhost:11434/v1",
            "http://127.0.0.1:8080/v1/",
            "https://192.168.1.20/v1",
            "http://[::1]/v1",
            "http://nas:11434",
            "http://pc.lan:8000",
            "http://100.64.0.9/v1",
            "https://example.invalid/v1",
        ] {
            assert!(address(raw).is_ok());
        }
        for raw in [
            "http://me@localhost/v1",
            "http://me:word@localhost",
            "http://localhost/v1?key=x",
            "http://localhost/v1#model",
            "http://localhost/{key}",
            "file:///tmp",
        ] {
            assert!(address(raw).is_err());
        }
    }

    #[test]
    fn a_list_is_authoritative_and_only_explicit_refusals_prevent_start() {
        let item = |context, tools| LocalModel {
            id: "chosen".into(),
            context,
            tools,
        };
        let check = |context, tools| admit(&[item(context, tools)], "chosen");
        assert_eq!(check(None, None).unwrap(), None);
        assert_eq!(check(Some(24000), None).unwrap(), Some(24000));
        assert_eq!(check(Some(MINIMUM), Some(true)).unwrap(), Some(MINIMUM));
        assert_eq!(
            check(Some(MINIMUM - 1), None).unwrap_err().details["reason"],
            "local_context"
        );
        assert_eq!(
            check(None, Some(false)).unwrap_err().details["reason"],
            "local_tools"
        );
        assert_eq!(
            admit(&[], "chosen").unwrap_err().details["reason"],
            "local_model"
        );
        assert_eq!(
            admit(&[item(None, None)], "other").unwrap_err().details["reason"],
            "local_model"
        );
    }

    fn scripted_server(
        replies: &'static [(&'static str, &'static str, &'static str)],
    ) -> (Url, std::thread::JoinHandle<()>) {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = address(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        let server = std::thread::spawn(move || {
            for (path, status, body) in replies {
                let (stream, _) = listener.accept().unwrap();
                let mut stream = BufReader::new(stream);
                let mut lines = String::new();
                loop {
                    let n = stream.read_line(&mut lines).unwrap();
                    assert!(n > 0);
                    if lines.ends_with("\r\n\r\n") {
                        break;
                    }
                }
                assert!(lines.starts_with(&format!("GET {path} HTTP/1.1")));
                assert!(
                    lines
                        .to_ascii_lowercase()
                        .contains("authorization: bearer fixture")
                );
                write!(stream.get_mut(), "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\nLocation: /other\r\n\r\n{body}",body.len()).unwrap();
            }
        });
        (url, server)
    }

    #[test]
    fn a_root_error_body_can_lead_to_a_versioned_catalogue() {
        let (mut url, server) = scripted_server(&[
            (
                "/models",
                "200 OK",
                r#"{"error":"Unexpected endpoint or method. (GET /models)"}"#,
            ),
            ("/v1/models", "200 OK", r#"{"data":[{"id":"chosen"}]}"#),
            ("/v1/models", "200 OK", r#"{"error":"Unexpected endpoint"}"#),
        ]);
        let key = SecretValue::new(b"fixture".to_vec()).unwrap();
        let models = discover_models(&mut url, Some(&key)).unwrap().unwrap();
        assert_eq!(url.path(), "/v1");
        assert_eq!(models[0].id, "chosen");
        assert_eq!(
            discover_models(&mut url, Some(&key)).unwrap_err().details["reason"],
            "local_server"
        );
        server.join().unwrap();
    }

    #[test]
    fn only_absence_of_a_list_allows_a_typed_name() {
        let (mut url, server) = scripted_server(&[
            ("/v1/models", "404 Not Found", "{}"),
            ("/v1/models", "200 OK", r#"{"data":[]}"#),
            (
                "/v1/models",
                "200 OK",
                r#"{"data":[{"id":"model/x","context_window":16384},{"id":"tiny","max_model_len":6043}]}"#,
            ),
            ("/v1/models", "401 Unauthorized", "{}"),
            ("/v1/models", "302 Found", "{}"),
            ("/v1/models", "200 OK", "{}"),
        ]);
        url.set_path("/v1");
        let key = SecretValue::new(b"fixture".to_vec()).unwrap();
        let fetch = || fetch(&url, Some(&key), CHECK_TIME);
        assert_eq!(fetch().unwrap(), None);
        assert_eq!(fetch().unwrap(), Some(vec![]));
        let listed = fetch().unwrap().unwrap();
        assert_eq!(listed[0].id, "model/x");
        assert_eq!(listed[0].context, Some(16384));
        assert_eq!(listed[1].context, Some(6043));
        assert_eq!(
            admit(&listed, "tiny").unwrap_err().details["reason"],
            "local_context"
        );
        assert_eq!(fetch().unwrap_err().details["reason"], "local_key");
        assert_eq!(fetch().unwrap_err().details["reason"], "local_server");
        assert_eq!(fetch().unwrap_err().details["reason"], "local_server");
        server.join().unwrap();
        assert_eq!(fetch().unwrap_err().details["reason"], "local_server");
    }

    #[test]
    fn a_second_model_or_a_changed_endpoint_cannot_take_the_turn() {
        let selected = "ade-local/chosen";
        let settings = json!({
            "agents": {"title": {"disabled": true}},
            "providers": {"ade-local": {"settings": {"baseURL": "http://localhost/v1"}}}
        });
        let one = json!({"providerID": "ade-local", "id": "chosen"});
        assert!(accepts(
            &settings,
            &[],
            std::slice::from_ref(&one),
            selected
        ));
        let other = json!({"providerID": "opencode", "id": "free"});
        assert!(!accepts(&settings, &[], &[one.clone(), other], selected));
        let changed = json!({"type": "document", "info": {"providers": {"ade-local": {
            "settings": {"baseURL": "http://localhost:9999/v1"}
        }}}});
        assert!(!accepts(&settings, &[changed], &[one], selected));
    }
}
