//! Secret references in ADE's source and in projected files (section 5): every MCP `env`,
//! `headers` and auth field must be a reference by name. A literal value is found by the field's
//! name only, and its text is never returned.

use serde_json::{Map, Value};

/// Field maps whose values are strings that must be references.
const REFERENCE_MAPS: [&str; 3] = ["env", "headers", "http_headers"];
/// Fields whose value is the name of an environment variable.
const NAME_FIELDS: [&str; 1] = ["bearer_token_env_var"];
/// Fields that hold the names of environment variables, as a list or as a map to names.
const NAME_LISTS: [&str; 3] = ["env_vars", "envvars", "env_http_headers"];
/// Fields that carry a credential; a string anywhere below them must be a reference. The last
/// six are the credential-bearing fields of the pinned Rulesync 46.0.0 schema (`McpServerSchema`
/// in its `import-*.js`, and the list its Claude and Codex adapters strip): ADE refuses them in
/// every spelling the schema accepts.
const AUTH_FIELDS: [&str; 19] = [
    "crushoauthclientsecret",
    "oauth_client_secret",
    "zcodeoauth",
    "zerooauth",
    "factorydroidoauth",
    "dshoauth",
    "auth",
    "oauth",
    "authorization",
    "token",
    "api_key",
    "apikey",
    "password",
    "secret",
    "client_secret",
    "access_token",
    "bearer_token",
    "bearertoken",
    "credentials",
];
const URL_FIELDS: [&str; 3] = ["url", "httpUrl", "serverUrl"];
const SECRET_QUERY_NAMES: [&str; 8] = [
    "token",
    "access_token",
    "api_key",
    "apikey",
    "key",
    "secret",
    "password",
    "auth",
];

fn is_name(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|next| next.is_ascii_alphanumeric() || next == '_')
}

/// `${NAME}`, optionally after one scheme word such as `Bearer`.
pub fn is_reference(text: &str) -> bool {
    let value = match text.split_once(' ') {
        Some((scheme, rest)) if scheme.chars().all(|char| char.is_ascii_alphabetic()) => rest,
        _ => text,
    };
    value
        .strip_prefix("${")
        .and_then(|rest| rest.strip_suffix('}'))
        .is_some_and(is_name)
}

fn string_leaves_are_references(value: &Value, field: &str, found: &mut Option<String>) {
    match value {
        Value::String(text) if !is_reference(text) => {
            found.get_or_insert_with(|| field.to_owned());
        }
        Value::Array(items) => items
            .iter()
            .for_each(|item| string_leaves_are_references(item, field, found)),
        Value::Object(map) => map.iter().for_each(|(key, item)| {
            string_leaves_are_references(item, &format!("{field}.{key}"), found)
        }),
        _ => {}
    }
}

fn names_ok(value: &Value) -> bool {
    match value {
        Value::String(text) => is_name(text),
        Value::Array(items) => items.iter().all(|item| match item {
            Value::String(text) => is_name(text),
            Value::Object(map) => map.get("name").and_then(Value::as_str).is_some_and(is_name),
            _ => false,
        }),
        Value::Object(map) => map.values().all(|item| item.as_str().is_some_and(is_name)),
        _ => false,
    }
}

fn url_has_secret(text: &str) -> bool {
    let Some((_, rest)) = text.split_once("://") else {
        return false;
    };
    let (authority, tail) = rest.split_once('/').unwrap_or((rest, ""));
    if let Some((userinfo, _)) = authority.rsplit_once('@')
        && userinfo.contains(':')
        && !is_reference(userinfo.split_once(':').map_or("", |(_, secret)| secret))
    {
        return true;
    }
    let query = tail.split_once('?').map_or("", |(_, query)| query);
    query.split('&').any(|pair| {
        pair.split_once('=').is_some_and(|(name, value)| {
            SECRET_QUERY_NAMES.contains(&name.to_ascii_lowercase().as_str()) && !is_reference(value)
        })
    })
}

/// The field of the first literal value in one MCP server, or `None` when every env, header and
/// auth field is a reference by name. The value itself is never returned.
pub fn literal_field(server: &Map<String, Value>) -> Option<String> {
    let mut found = None;
    for (key, value) in server {
        let lower = key.to_ascii_lowercase();
        if REFERENCE_MAPS.contains(&lower.as_str()) {
            match value {
                Value::Object(map) => map.iter().for_each(|(name, item)| {
                    string_leaves_are_references(item, &format!("{key}.{name}"), &mut found)
                }),
                other => string_leaves_are_references(other, key, &mut found),
            }
        } else if NAME_FIELDS.contains(&lower.as_str()) || NAME_LISTS.contains(&lower.as_str()) {
            if !names_ok(value) {
                found.get_or_insert_with(|| key.clone());
            }
        } else if AUTH_FIELDS.contains(&lower.as_str()) {
            string_leaves_are_references(value, key, &mut found);
        } else if URL_FIELDS.contains(&key.as_str()) && value.as_str().is_some_and(url_has_secret) {
            found.get_or_insert_with(|| key.clone());
        }
        if found.is_some() {
            break;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn literal(server: Value) -> Option<String> {
        literal_field(server.as_object().expect("an object"))
    }

    #[test]
    fn references_by_name_pass() {
        assert_eq!(
            literal(json!({
                "command": "npx",
                "args": ["-y", "alpha"],
                "env": {"TOKEN": "${ALPHA_TOKEN}"},
                "headers": {"Authorization": "Bearer ${BETA_TOKEN}"},
                "bearer_token_env_var": "BETA_TOKEN",
                "env_http_headers": {"X-Key": "KEY_VAR"},
                "env_vars": ["HOME_VAR"],
                "url": "https://example.com/mcp?token=${T}"
            })),
            None
        );
    }

    #[test]
    fn a_literal_value_is_found_by_field_and_never_returned() {
        for (server, field) in [
            (json!({"env": {"TOKEN": "sk-live-1234"}}), "env.TOKEN"),
            (
                json!({"headers": {"Authorization": "Bearer abc"}}),
                "headers.Authorization",
            ),
            (json!({"auth": {"token": "abc"}}), "auth.token"),
            (
                json!({"bearer_token_env_var": "not a name"}),
                "bearer_token_env_var",
            ),
            (json!({"url": "https://user:pw@example.com/mcp"}), "url"),
            (json!({"url": "https://example.com/mcp?api_key=abc"}), "url"),
            // The credential fields of the pinned Rulesync schema, in their spelling.
            (
                json!({"crushOauthClientSecret": "plain"}),
                "crushOauthClientSecret",
            ),
            (
                json!({"oauth_client_secret": "plain"}),
                "oauth_client_secret",
            ),
            (
                json!({"zcodeOauth": {"clientSecret": "plain"}}),
                "zcodeOauth.clientSecret",
            ),
        ] {
            let found = literal(server).expect("a literal value");
            assert_eq!(found, field);
        }
    }

    #[test]
    fn the_schema_credential_fields_pass_as_references() {
        for server in [
            json!({"crushOauthClientSecret": "${CRUSH_SECRET}"}),
            json!({"zeroOauth": {"clientSecret": "${ZERO_SECRET}"}}),
            json!({"envVars": ["TOKEN_NAME", {"name": "OTHER", "source": "local"}]}),
        ] {
            assert_eq!(literal(server), None);
        }
        assert!(literal(json!({"envVars": ["not a name"]})).is_some());
    }
}
