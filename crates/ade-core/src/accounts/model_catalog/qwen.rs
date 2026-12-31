//! Offline catalogue for the configured provider of a scoped Qwen Code launch.

use std::{
    collections::HashMap,
    ffi::OsStr,
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};

use ade_platform::{
    Environment, Paths, has_single_file_link, open_regular_nofollow, same_file_revision,
};
use serde_json::{Map, Value};

use super::{
    AccountKind, CatalogueFiles, DefaultModelSource, Snapshot, Source, Why, label, model, model_id,
    parse_rows, watch_absence, watch_file,
};
use crate::agents::qwen::billing_settings;

const OAUTH: &str = "qwen-oauth";
const SUBSCRIPTION: &str = "qwen-subscription";
const PROTOCOLS: &[&str] = &[
    "openai",
    "openai-responses",
    "anthropic",
    "gemini",
    "vertex-ai",
];

/// The caller verifies the selected account binding before and after the read.
/// Pass the actual launch directory and environment with the final QWEN_HOME selection,
/// before ADE adds generated defaults for hooks, effort and memory. The returned
/// default describes a launch with no explicit model selection.
#[cfg(test)]
fn configured(
    kind: AccountKind,
    home: &Path,
    owner_home: &Path,
    cwd: &Path,
    env: &Environment,
    auth_flag: Option<&str>,
) -> Result<(Option<String>, Snapshot), Why> {
    configured_for_scope(kind, home, owner_home, cwd, env, auth_flag, None)
        .map(|(default, snapshot)| (default.map(|(model, _)| model), snapshot))
}

pub(super) fn configured_scoped(
    paths: &dyn Paths,
    kind: AccountKind,
    home: &Path,
    cwd: &Path,
    env: &Environment,
    evidence: Option<&mut CatalogueFiles>,
) -> Result<(Option<(String, DefaultModelSource)>, Snapshot), Why> {
    configured_for_scope(
        kind,
        home,
        paths.home(),
        cwd,
        env,
        None,
        evidence.map(|files| (paths, files)),
    )
}

fn configured_for_scope(
    kind: AccountKind,
    home: &Path,
    owner_home: &Path,
    cwd: &Path,
    env: &Environment,
    auth_flag: Option<&str>,
    mut evidence: Option<(&dyn Paths, &mut CatalogueFiles)>,
) -> Result<(Option<(String, DefaultModelSource)>, Snapshot), Why> {
    if !matches!(kind, AccountKind::ApiKey | AccountKind::Prepaid)
        || ![home, owner_home, cwd]
            .iter()
            .all(|path| path.is_absolute())
    {
        // ADE routes subscription launches to Qwen sign-in or leaves auth to layered
        // settings. Neither case qualifies an API-key catalogue for a stored subscription.
        return Err(Why::Unsupported);
    }

    let real_cwd = fs::canonicalize(cwd).map_err(|_| Why::Unsupported)?;
    let real_owner = fs::canonicalize(owner_home).map_err(|_| Why::Unsupported)?;
    let real_home = fs::canonicalize(home).map_err(|_| Why::Unsupported)?;
    // Either launch environment hint can affect which user settings Qwen sees.
    for path in ["HOME", "USERPROFILE"]
        .iter()
        .filter_map(|name| env.get(OsStr::new(name)))
        .filter(|path| !path.is_empty())
    {
        if !Path::new(path).is_absolute()
            || fs::canonicalize(path).map_err(|_| Why::Unsupported)? != real_owner
        {
            return Err(Why::Unsupported);
        }
    }
    let selected_home = env
        .get(OsStr::new("QWEN_HOME"))
        .filter(|value| !value.is_empty())
        .map_or_else(|| owner_home.join(".qwen"), PathBuf::from);
    if !selected_home.is_absolute() {
        return Err(Why::Unsupported);
    }
    if let Some((paths, files)) = &mut evidence {
        files.watch_directory(*paths, owner_home)?;
        files.watch_directory(*paths, &selected_home)?;
    }
    if fs::canonicalize(&selected_home).map_err(|_| Why::Unsupported)? != real_home {
        return Err(Why::Unsupported);
    }
    let paths = billing_settings(env, &real_cwd, &real_home);
    let raw = scoped_settings(&paths, &real_cwd, &real_home, &real_owner, evidence)?;
    let result = settings_with_source(&raw, env, auth_flag)?;

    // An atomic replacement, a partial write or an added override can invalidate both
    // the rows and the default while they are being resolved.
    if scoped_settings(&paths, &real_cwd, &real_home, &real_owner, None)? != raw {
        return Err(Why::InvalidCatalog);
    }
    Ok(result)
}

fn scoped_settings(
    paths: &[PathBuf; 4],
    cwd: &Path,
    home: &Path,
    owner_home: &Path,
    mut evidence: Option<(&dyn Paths, &mut CatalogueFiles)>,
) -> Result<Value, Why> {
    let [system, workspace, user, defaults] = paths;
    // Qwen applies system overrides above workspace and user, with defaults below
    // them. Trust filtering, migration and environment expansion can affect the merge.
    // Qualify the user layer only when it is the sole possible route source. Probe
    // for overrides without opening them, including overrides named in the environment.
    let mut absent = |path: &Path| -> Result<(), Why> {
        require_absent(path)?;
        watch_absence(evidence.as_mut().map(|(_, files)| &mut **files), path);
        Ok(())
    };
    absent(system)?;
    absent(defaults)?;
    if workspace != user {
        absent(workspace)?;
    }
    for path in [
        home.join(".env"),
        owner_home.join(".env"),
        owner_home.join(".qwen/.env"),
    ] {
        absent(&path)?;
    }
    for ancestor in cwd.ancestors().take_while(|path| *path != owner_home) {
        absent(&ancestor.join(".env"))?;
        absent(&ancestor.join(".qwen/.env"))?;
    }
    if let Some((paths, files)) = evidence {
        watch_file(Some(files), paths, user, true)?;
    }
    const MAX_BYTES: u64 = 4 * 1024 * 1024;
    let file = open_regular_nofollow(user).map_err(|error| match error.kind() {
        ErrorKind::NotFound => Why::Unsupported,
        ErrorKind::PermissionDenied => Why::AccessDenied,
        _ => Why::InvalidCatalog,
    })?;
    let before = file.metadata().map_err(|_| Why::InvalidCatalog)?;
    if !has_single_file_link(&file, &before)
        || fs::canonicalize(user).as_deref().ok() != Some(user.as_path())
    {
        return Err(Why::AccessDenied);
    }
    if before.len() > MAX_BYTES {
        return Err(Why::InvalidCatalog);
    }
    let mut text = String::new();
    let count = (&file)
        .take(MAX_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|_| Why::InvalidCatalog)? as u64;
    let after = file.metadata().map_err(|_| Why::InvalidCatalog)?;
    if count != after.len() || count > MAX_BYTES || !same_file_revision(&before, &after) {
        return Err(Why::InvalidCatalog);
    }
    serde_json::from_str::<Value>(&crate::agents::qwen::strip_comments(&text))
        .ok()
        .filter(Value::is_object)
        .ok_or(Why::InvalidCatalog)
}

fn require_absent(path: &Path) -> Result<(), Why> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) if error.kind() == ErrorKind::PermissionDenied => Err(Why::AccessDenied),
        Err(_) => Err(Why::InvalidCatalog),
        Ok(_) => Err(Why::Unsupported),
    }
}

/// Parse the qualified user layer. Keep the settings fixture test on this entry point.
#[cfg(test)]
pub(super) fn settings(
    raw: &Value,
    env: &Environment,
    auth_flag: Option<&str>,
) -> Result<(Option<String>, Snapshot), Why> {
    settings_with_source(raw, env, auth_flag)
        .map(|(default, snapshot)| (default.map(|(model, _)| model), snapshot))
}

fn settings_with_source(
    raw: &Value,
    env: &Environment,
    auth_flag: Option<&str>,
) -> Result<(Option<(String, DefaultModelSource)>, Snapshot), Why> {
    if !raw.is_object()
        || raw
            .get("$version")
            .is_some_and(|value| !matches!(value.as_u64(), Some(3 | 4)))
    {
        return Err(Why::InvalidCatalog);
    }
    if ["selectedAuthType", "enforcedAuthType", "useExternalAuth"]
        .iter()
        .any(|key| raw.get(key).is_some())
    {
        return Err(Why::Unsupported);
    }
    let security = object(raw, "security")?.unwrap_or(&Value::Null);
    let auth = object(security, "auth")?.unwrap_or(&Value::Null);
    let selected = nonempty(string(auth, "selectedType")?);
    let enforced = nonempty(string(auth, "enforcedType")?);
    // Auth flag outranks settings. An environment-inferred route has no qualified
    // configured scope, and OAuth inventories belong to the native client.
    let auth_type = auth_flag.or(selected).ok_or(Why::Unsupported)?;
    if !PROTOCOLS.contains(&auth_type)
        || enforced.is_some_and(|value| value != auth_type)
        || auth.get("useExternal").is_some_and(|value| value != false)
        || nonempty(string(auth, "baseUrl")?).is_some()
    {
        return Err(Why::Unsupported);
    }
    let protocols = object(raw, "providerProtocol")?;
    let (model_vars, route_vars): (&[&str], &[&str]) = match auth_type {
        "openai" | "openai-responses" => (
            &["OPENAI_MODEL", "QWEN_MODEL"],
            &["OPENAI_BASE_URL", "OPENAI_WIRE_API"],
        ),
        "anthropic" => (&["ANTHROPIC_MODEL"], &["ANTHROPIC_BASE_URL"]),
        "gemini" => (&["GEMINI_MODEL"], &["GOOGLE_GENAI_USE_VERTEXAI"]),
        "vertex-ai" => (&["GOOGLE_MODEL"], &[]),
        _ => return Err(Why::Unsupported),
    };
    let settings_env = object(raw, "env")?;
    if route_vars.iter().chain(&["QWEN_CODE_SIMPLE"]).any(|name| {
        env.get(OsStr::new(name))
            .is_some_and(|value| !value.is_empty())
    }) || settings_env.and_then(Value::as_object).is_some_and(|vars| {
        vars.keys().any(|name| {
            route_vars
                .iter()
                .chain(model_vars)
                .chain(&[
                    "QWEN_HOME",
                    "QWEN_CODE_SIMPLE",
                    "QWEN_CODE_SYSTEM_SETTINGS_PATH",
                    "QWEN_CODE_SYSTEM_DEFAULTS_PATH",
                ])
                .any(|key| name.eq_ignore_ascii_case(key))
        })
    }) {
        return Err(Why::Unsupported);
    }

    let providers = object(raw, "modelProviders")?
        .and_then(Value::as_object)
        .ok_or(Why::Unsupported)?;
    let model_settings = object(raw, "model")?.unwrap_or(&Value::Null);
    let configured_default = nonempty(string(model_settings, "name")?);
    let default_url = nonempty(string(model_settings, "baseUrl")?);
    let default = configured_default.or_else(|| {
        model_vars
            .iter()
            .filter_map(|name| env.get(OsStr::new(name)))
            .find(|value| !value.is_empty())
            .and_then(OsStr::to_str)
    });
    let provider = selected_provider(providers, protocols, auth_type, default)?;
    let protocol = provider_protocol(protocols, provider).ok_or(Why::Unsupported)?;
    let entries = providers.get(provider).ok_or(Why::Unsupported)?;

    let mut seen: HashMap<String, (&str, String)> = HashMap::new();
    let mut default_model = None;
    let rows = parse_rows(entries, |entry| {
        let id = entry["id"]
            .as_str()
            .and_then(model_id)
            .ok_or(Why::InvalidCatalog)?;
        let wire = wire_protocol(entry, protocol)?;
        let base_url = nonempty(string(entry, "baseUrl")?);
        if (protocol == "anthropic" && base_url.is_none())
            || base_url.is_some_and(|value| {
                value.contains('$')
                    || !url::Url::parse(value).is_ok_and(|url| {
                        matches!(url.scheme(), "http" | "https") && url.host().is_some()
                    })
            })
            || string(entry, "envKey")?.is_some_and(|value| value.is_empty() || value.contains('$'))
        {
            return Err(Why::InvalidCatalog);
        }
        if id.split_once(':').is_some_and(|(prefix, _)| {
            PROTOCOLS.contains(&prefix) || matches!(prefix, OAUTH | SUBSCRIPTION)
        }) {
            // Current Qwen can interpret a provider prefix as an explicit auth selection.
            return Err(Why::Unsupported);
        }
        let image_only = entry
            .get("imageOnly")
            .map(|value| value.as_bool().ok_or(Why::InvalidCatalog))
            .transpose()?
            .unwrap_or(false);
        if let Some((previous_wire, previous_url)) = seen.get(&id) {
            return if *previous_wire == wire
                && previous_url.as_str() == base_url.unwrap_or_default()
            {
                Ok(None) // The first exact route wins.
            } else {
                Err(Why::Unsupported)
            };
        }
        seen.insert(id.clone(), (wire, base_url.unwrap_or_default().to_owned()));
        if image_only || !matches_auth(auth_type, protocol, wire, entry) {
            return Ok(None);
        }
        if default == Some(id.as_str())
            && (configured_default.is_none() || default_url.is_none() || default_url == base_url)
        {
            let source = if configured_default.is_some() {
                DefaultModelSource::AccountSettings
            } else {
                DefaultModelSource::LaunchEnvironment
            };
            default_model = Some((id.clone(), source));
        }
        Ok(Some(model(id, label(&entry["name"]), None)))
    })?;

    reject_collisions(providers, protocols, provider, auth_type, &seen)?;
    Ok((
        default_model,
        Snapshot {
            rows,
            codex_image_input: Default::default(),
            source: Source::Configured,
            fetched_at: None,
        },
    ))
}

fn object<'a>(parent: &'a Value, key: &str) -> Result<Option<&'a Value>, Why> {
    parent
        .get(key)
        .map(|value| {
            value
                .is_object()
                .then_some(value)
                .ok_or(Why::InvalidCatalog)
        })
        .transpose()
}

fn string<'a>(parent: &'a Value, key: &str) -> Result<Option<&'a str>, Why> {
    parent
        .get(key)
        .map(|value| value.as_str().ok_or(Why::InvalidCatalog))
        .transpose()
}

fn nonempty(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.is_empty())
}

fn provider_protocol<'a>(protocols: Option<&'a Value>, provider: &'a str) -> Option<&'a str> {
    if matches!(provider, OAUTH | SUBSCRIPTION) {
        return None;
    }
    let protocol = match protocols.and_then(|map| map.get(provider)) {
        Some(mapped) => mapped.as_str()?,
        None => provider,
    };
    PROTOCOLS.contains(&protocol).then_some(protocol)
}

fn compatible(auth: &str, protocol: &str) -> bool {
    auth == protocol
        || (matches!(auth, "openai" | "openai-responses")
            && matches!(protocol, "openai" | "openai-responses"))
}

fn matches_auth(auth: &str, protocol: &str, wire: &str, entry: &Value) -> bool {
    auth == wire
        || (compatible(auth, wire)
            && (protocol == "openai-responses" || entry.get("wireApi").is_some()))
}

fn selected_provider<'a>(
    providers: &'a Map<String, Value>,
    protocols: Option<&Value>,
    auth_type: &'a str,
    default: Option<&str>,
) -> Result<&'a str, Why> {
    // Qwen persists protocol auth types. The selected model can identify its custom
    // provider bucket because Qwen searches the registry across compatible buckets.
    let mut found = None;
    if let Some(default) = default {
        for (provider, entries) in providers {
            let Some(protocol) = provider_protocol(protocols, provider) else {
                continue;
            };
            for entry in entries.as_array().into_iter().flatten() {
                if entry["id"].as_str() == Some(default)
                    && matches_auth(auth_type, protocol, wire_protocol(entry, protocol)?, entry)
                {
                    if found.replace(provider.as_str()).is_some() {
                        return Err(Why::Unsupported);
                    }
                    break;
                }
            }
        }
    }
    let provider = found.unwrap_or(auth_type);
    provider_protocol(protocols, provider)
        .filter(|protocol| compatible(auth_type, protocol))
        .map(|_| provider)
        .ok_or(Why::Unsupported)
}

fn wire_protocol<'a>(entry: &Value, protocol: &'a str) -> Result<&'a str, Why> {
    match (protocol, string(entry, "wireApi")?) {
        (_, None) => Ok(protocol),
        ("openai" | "openai-responses", Some("chat-completions")) => Ok("openai"),
        ("openai" | "openai-responses", Some("responses")) => Ok("openai-responses"),
        _ => Err(Why::InvalidCatalog),
    }
}

fn reject_collisions(
    providers: &Map<String, Value>,
    protocols: Option<&Value>,
    provider: &str,
    protocol: &str,
    seen: &HashMap<String, (&str, String)>,
) -> Result<(), Why> {
    for (other, entries) in providers {
        if other == provider {
            continue;
        }
        let Some(other_protocol) = provider_protocol(protocols, other) else {
            continue;
        };
        let entries = entries.as_array().ok_or(Why::InvalidCatalog)?;
        for entry in entries {
            wire_protocol(entry, other_protocol)?;
            // Qwen searches across buckets mapped to the same protocol, and a plain
            // --model ID cannot pin the provider bucket or wire transport.
            if compatible(protocol, other_protocol)
                && entry["id"].as_str().is_some_and(|id| seen.contains_key(id))
            {
                return Err(Why::Unsupported);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn settings_fixture() -> Value {
        json!({
            "$version": 4,
            "security": {"auth": {"selectedType": "openai"}},
            "model": {"name": "fixture-new/model-27"},
            "modelProviders": {
                "openai": [
                    {"id": "fixture-new/model-27", "name": "New model"},
                    {"id": "fixture-second"},
                ],
                "anthropic": [
                    {"id": "fixture-anthropic", "baseUrl": "https://fixture.invalid"},
                ],
            },
        })
    }

    #[test]
    fn auth_flag_selects_its_own_provider_and_withholds_an_unrelated_default() {
        let mut raw = settings_fixture();
        let mut env = Environment::new();
        env.set("QWEN_OAUTH", "1");
        env.set("OPENAI_MODEL", "fixture-second");
        let (default, catalogue) = settings(&raw, &env, None).unwrap();
        assert_eq!(default.as_deref(), Some("fixture-new/model-27"));
        assert_eq!(catalogue.source, Source::Configured);
        assert_eq!(catalogue.fetched_at, None);
        assert_eq!(catalogue.rows.len(), 2);
        assert_eq!(catalogue.rows[0].id, "fixture-new/model-27");
        assert_eq!(catalogue.rows[0].display_name.as_deref(), Some("New model"));
        assert_eq!(catalogue.rows[0].efforts, None);
        assert_eq!(catalogue.rows[0].output_micros_per_mtok, None);
        assert_eq!(catalogue.rows[1].id, "fixture-second");

        let (default, catalogue) = settings(&raw, &env, Some("anthropic")).unwrap();
        assert_eq!(default, None);
        assert_eq!(catalogue.rows.len(), 1);
        assert_eq!(catalogue.rows[0].id, "fixture-anthropic");

        for auth in [SUBSCRIPTION, OAUTH] {
            raw["modelProviders"][auth] = json!([{"id": "fixture-oauth-row"}]);
            assert!(matches!(
                settings(&raw, &env, Some(auth)),
                Err(Why::Unsupported)
            ));
        }
        raw["security"]["auth"]["enforcedType"] = json!("openai");
        assert!(matches!(
            settings(&raw, &env, Some("anthropic")),
            Err(Why::Unsupported)
        ));

        raw.as_object_mut().unwrap().remove("model");
        assert_eq!(
            settings(&raw, &env, None).unwrap().0.as_deref(),
            Some("fixture-second")
        );
        env.set("OPENAI_BASE_URL", "https://fixture.invalid");
        assert!(matches!(settings(&raw, &env, None), Err(Why::Unsupported)));
    }

    #[test]
    fn custom_provider_requires_a_mapping_and_a_unique_launch_route() {
        let mut raw = settings_fixture();
        let rows = raw["modelProviders"]["openai"].take();
        let providers = raw["modelProviders"].as_object_mut().unwrap();
        providers.remove("openai");
        providers.insert("fixture-provider".into(), rows);
        let env = Environment::new();
        assert!(matches!(settings(&raw, &env, None), Err(Why::Unsupported)));

        raw["providerProtocol"] = json!({"fixture-provider": "openai"});
        let (_, catalogue) = settings(&raw, &env, None).unwrap();
        assert_eq!(catalogue.rows.len(), 2);
        assert!(matches!(
            settings(&raw, &env, Some("fixture-provider")),
            Err(Why::Unsupported)
        ));

        raw["modelProviders"]["openai"] = json!([
            {"id": "fixture-new/model-27", "baseUrl": "https://other.fixture.invalid"}
        ]);
        assert!(matches!(settings(&raw, &env, None), Err(Why::Unsupported)));
    }

    #[test]
    fn rejects_invalid_or_ambiguous_rows_and_accepts_a_valid_empty_list() {
        let mut raw = settings_fixture();
        let env = Environment::new();
        for invalid in [
            json!({}),
            json!({"id": "bad id"}),
            json!({"id": "fixture", "wireApi": "unknown"}),
        ] {
            raw["modelProviders"]["openai"][1] = invalid;
            assert!(matches!(
                settings(&raw, &env, None),
                Err(Why::InvalidCatalog)
            ));
        }
        raw["modelProviders"]["openai"][1] =
            json!({"id": "fixture-new/model-27", "wireApi": "responses"});
        assert!(matches!(settings(&raw, &env, None), Err(Why::Unsupported)));

        raw["modelProviders"]["openai"] = json!([]);
        let (default, catalogue) = settings(&raw, &env, None).unwrap();
        assert!(catalogue.rows.is_empty());
        assert_eq!(default, None);
    }

    #[test]
    fn supplied_owner_home_hints_must_match_the_launch_owner() {
        let root = tempfile::tempdir().unwrap();
        let owner = root.path();
        let home = owner.join(".qwen");
        let cwd = owner.join("Work tree");
        let other = owner.join("Other home");
        for dir in [&home, &cwd, &other] {
            fs::create_dir(dir).unwrap();
        }
        fs::write(home.join("settings.json"), settings_fixture().to_string()).unwrap();
        let mut env = Environment::new();
        env.set("QWEN_CODE_SYSTEM_SETTINGS_PATH", "system/settings.json");
        env.set("QWEN_CODE_SYSTEM_DEFAULTS_PATH", "system/defaults.json");
        let read =
            |env: &Environment| configured(AccountKind::ApiKey, &home, owner, &cwd, env, None);

        for (home_hint, profile_hint) in [
            (None, None),
            (Some(owner), None),
            (None, Some(owner)),
            (Some(owner), Some(owner)),
        ] {
            let mut env = env.clone();
            if let Some(path) = home_hint {
                env.set("HOME", path.as_os_str());
            }
            if let Some(path) = profile_hint {
                env.set("USERPROFILE", path.as_os_str());
            }
            let (default, catalogue) = read(&env).unwrap();
            assert_eq!(default.as_deref(), Some("fixture-new/model-27"));
            assert_eq!(catalogue.rows[0].id, "fixture-new/model-27");
        }

        // An explicit QWEN_HOME can select the registered profile, while the owner
        // hints still determine which other user files Qwen might load.
        env.set("QWEN_HOME", home.as_os_str());
        for (home_hint, profile_hint) in [(owner, other.as_path()), (other.as_path(), owner)] {
            env.set("HOME", home_hint.as_os_str());
            env.set("USERPROFILE", profile_hint.as_os_str());
            assert!(matches!(read(&env), Err(Why::Unsupported)));
        }
    }

    #[test]
    fn rereads_only_the_bound_home_and_declines_unqualified_overlays() {
        let root = tempfile::tempdir().unwrap();
        let owner = root.path();
        let home = owner.join("Selected profile");
        let cwd = owner.join("Work tree");
        fs::create_dir(&home).unwrap();
        fs::create_dir_all(cwd.join(".qwen")).unwrap();
        let mut env = Environment::new();
        env.set("QWEN_HOME", home.as_os_str());
        env.set("QWEN_CODE_SYSTEM_SETTINGS_PATH", "system/settings.json");
        env.set("QWEN_CODE_SYSTEM_DEFAULTS_PATH", "system/defaults.json");
        let read = |kind| configured(kind, &home, owner, &cwd, &env, None);
        let path = home.join("settings.json");
        let mut raw = settings_fixture();
        fs::write(&path, format!("\u{feff}// fixture\n{raw}")).unwrap();

        assert!(matches!(
            configured(AccountKind::ApiKey, owner, owner, &cwd, &env, None),
            Err(Why::Unsupported)
        ));
        assert_eq!(
            read(AccountKind::ApiKey).unwrap().1.rows[0].id,
            "fixture-new/model-27"
        );
        assert_eq!(read(AccountKind::Prepaid).unwrap().1.rows.len(), 2);
        assert!(matches!(
            read(AccountKind::Subscription),
            Err(Why::Unsupported)
        ));

        fs::create_dir(cwd.join("system")).unwrap();
        for overlay in [
            "system/settings.json",
            "system/defaults.json",
            ".qwen/settings.json",
            ".env",
        ] {
            let overlay = cwd.join(overlay);
            fs::write(&overlay, "{}").unwrap();
            assert!(matches!(read(AccountKind::ApiKey), Err(Why::Unsupported)));
            fs::remove_file(overlay).unwrap();
        }

        fs::write(&path, "{\"modelProviders\":").unwrap();
        assert!(matches!(
            read(AccountKind::ApiKey),
            Err(Why::InvalidCatalog)
        ));
        raw["security"]["auth"]["selectedType"] = json!("anthropic");
        fs::write(&path, raw.to_string()).unwrap();
        let (default, catalogue) = read(AccountKind::ApiKey).unwrap();
        assert_eq!(default, None);
        assert_eq!(catalogue.rows[0].id, "fixture-anthropic");

        fs::remove_file(path).unwrap();
        assert!(matches!(read(AccountKind::ApiKey), Err(Why::Unsupported)));
    }
}
