//! The person's server is a destination, never an account.

use std::{ffi::OsStr, path::Path};

use ade_platform::{Environment, HostOs, Platform};
use serde_json::{Value, json};
use url::{Host, Url};

use super::{CONTENT, isolated_environment, prepare_home};
use crate::{
    agents::claude::{LaunchAccount, LaunchPlan},
    ipc::{error, internal},
    wire::{
        accounts::{AccountKind, InstallPlatform, LocalServerSupport, ResolvedBy},
        agents::{AccountClient, LocalDestination, StartArgs},
        common::{Error, ErrorCode},
    },
};

type Failure = Error<ErrorCode>;

const PROVIDER: &str = "ade-local";
const VERSIONS: &str = "2.4.1 / 2.5.1";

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
        || local.id.is_some()
    {
        return Err(selection());
    }
    address(&local.address)?;
    model(local)?;
    Ok(())
}

fn address(raw: &str) -> Result<Url, Failure> {
    let mut url = Url::parse(raw).map_err(|_| selection())?;
    let local = match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Some(Host::Ipv6(ip)) => {
            ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local()
        }
        Some(Host::Domain(name)) => name == "localhost" || name.ends_with(".local"),
        None => false,
    };
    if !local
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
    Ok(url)
}

pub(crate) fn model(local: &LocalDestination) -> Result<String, Failure> {
    crate::accounts::model_id(&format!("{PROVIDER}/{}", local.model))
        .filter(|_| !local.model.is_empty())
        .ok_or_else(selection)
}

/// An isolated history for this destination, even when the role later changes servers.
pub(crate) fn client(
    platform: &Platform,
    cwd: &Path,
    env: &mut Environment,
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
    for name in [
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ] {
        env.remove(OsStr::new(name));
    }
    Ok(LaunchAccount {
        account_id: String::new(),
        resolved_by: ResolvedBy::Explicit,
        kind: AccountKind::Subscription,
        program,
        home: Some(home),
        client_version: Some(version),
    })
}

pub(crate) fn bind(plan: &mut LaunchPlan, local: &LocalDestination) -> Result<(), Failure> {
    let name = model(local)?;
    let provider = json!({
        "name": "Your model server",
        "package": "@opencode/ai/providers/openai-compatible",
        "settings": {"baseURL": address(&local.address)?.as_str().trim_end_matches('/')},
        "models": { (local.model.clone()): {
            "capabilities": {"tools": true, "input": ["text"], "output": ["text"]},
            "limit": {"context": 32000, "output": 4096}
        }}
    });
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
    plan.recorded["local"] = json!(local);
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
    let expected = &provider["settings"]["baseURL"];
    settings["agents"]["title"]["disabled"] == true
        && !models.is_empty()
        && models.iter().all(|value| {
            super::choice::Model::read(value).is_some_and(|model| model.name == selected)
        })
        && entries
            .iter()
            .filter(|entry| entry["type"] == "document")
            .all(|entry| {
                let info = &entry["info"];
                let other = &info["providers"][PROVIDER];
                (info["model"].is_null()
                    || super::choice::Model::read(&info["model"])
                        .is_some_and(|model| model.name == selected))
                    && (other.is_null()
                        || (other["settings"]["baseURL"] == *expected
                            && other["package"] == provider["package"]
                            && other["settings"]["apiKey"].is_null()))
                    && (info["agents"]["title"].is_null()
                        || info["agents"]["title"]["disabled"] == true)
            })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_server_on_this_computer_or_the_home_network_is_a_destination() {
        for raw in [
            "http://localhost:11434/v1",
            "http://127.0.0.1:8080/v1/",
            "https://192.168.1.20/v1",
            "http://[::1]/v1",
        ] {
            assert!(address(raw).is_ok());
        }
        for raw in [
            "http://me@localhost/v1",
            "http://me:word@localhost",
            "http://localhost/v1?key=x",
            "https://example.invalid/v1",
            "file:///tmp",
        ] {
            assert!(address(raw).is_err());
        }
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
