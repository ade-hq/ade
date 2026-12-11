//! Reviewed hooks (3.4). A hook runs commands in the client, so a hook that the owner did not
//! review in ADE must never reach generation: the scratch copy of `hooks.jsonc` is cut down to the
//! hooks recorded as approved for the client being projected before Rulesync reads it.

use serde_json::{Map, Value};

use super::{
    Client,
    hashing::{canonical_json, sha256_hex},
    jsonc,
};

/// One hook the owner reviewed and enabled for one client under one event. The event is part of
/// the identity: the same command under another event runs at another moment and needs its own
/// review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookApproval {
    pub client: Client,
    /// The event name as the source file spells it (`sessionStart`, `stop`).
    pub event: String,
    /// [`hook_hash`] of the hook as reviewed.
    pub hook: String,
}

/// SHA-256 of the hook's canonical JSON: the identity under which a review is recorded.
pub fn hook_hash(hook: &Value) -> String {
    sha256_hex(canonical_json(hook).as_bytes())
}

fn keep_approved(hooks: &mut Map<String, Value>, client: Client, approvals: &[HookApproval]) {
    hooks.retain(|event, entries| {
        let Value::Array(list) = entries else {
            return false;
        };
        list.retain(|hook| {
            let hash = hook_hash(hook);
            approvals.iter().any(|approval| {
                approval.client == client && approval.event == *event && approval.hook == hash
            })
        });
        !list.is_empty()
    });
}

/// The hooks document with only the approved hooks of `client`, or `None` when no hook is
/// approved: Rulesync then gets no hooks file at all. An unreadable document counts as having no
/// approved hook. The shared `hooks` map and every tool-scoped `<tool>.hooks` block are cut the
/// same way.
pub fn approved_only(bytes: &[u8], client: Client, approvals: &[HookApproval]) -> Option<Vec<u8>> {
    let Some(Value::Object(mut document)) = jsonc::parse(bytes) else {
        return None;
    };
    let mut any = false;
    for (key, value) in document.iter_mut() {
        let hooks = if key == "hooks" {
            value.as_object_mut()
        } else {
            value.get_mut("hooks").and_then(Value::as_object_mut)
        };
        if let Some(hooks) = hooks {
            keep_approved(hooks, client, approvals);
            any |= !hooks.is_empty();
        }
    }
    any.then(|| canonical_json(&Value::Object(document)).into_bytes())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn only_the_hooks_approved_for_the_client_stay() {
        let reviewed = json!({"type": "command", "command": "echo reviewed"});
        let other = json!({"type": "command", "command": "echo unreviewed"});
        let document = json!({
            "version": 1,
            "hooks": {"sessionStart": [reviewed, other], "stop": [other]},
            "claudecode": {"hooks": {"stop": [other]}}
        })
        .to_string();
        let approvals = [HookApproval {
            client: Client::ClaudeCode,
            event: "sessionStart".to_owned(),
            hook: hook_hash(&reviewed),
        }];
        let kept: Value = serde_json::from_slice(
            &approved_only(document.as_bytes(), Client::ClaudeCode, &approvals).unwrap(),
        )
        .unwrap();
        assert_eq!(
            kept,
            json!({"version": 1, "hooks": {"sessionStart": [reviewed]}, "claudecode": {"hooks": {}}})
        );
        // The same body under another event is not approved: it runs at another moment.
        let moved = json!({"hooks": {"stop": [reviewed]}}).to_string();
        assert_eq!(
            approved_only(moved.as_bytes(), Client::ClaudeCode, &approvals),
            None
        );
        // The same approval does not cover another client, and nothing approved means no file.
        assert_eq!(
            approved_only(document.as_bytes(), Client::Codex, &approvals),
            None
        );
        assert_eq!(
            approved_only(document.as_bytes(), Client::ClaudeCode, &[]),
            None
        );
        assert_eq!(
            approved_only(b"not json", Client::ClaudeCode, &approvals),
            None
        );
    }
}
