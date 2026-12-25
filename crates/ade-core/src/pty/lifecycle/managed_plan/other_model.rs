//! What a person reads of a role that ADE went on with on another model (pick.md, "What the agent's
//! tab says").

use uuid::Uuid;

use super::*;
use crate::{
    store::HandoverSide,
    tasks::vendors::vendor,
    wire::{
        pick::{DecisionRecord, IntentLabel},
        tasks::TaskVendor,
    },
};

/// What a person is told, and the picker's reasons it stands for. The first that applies is said.
const REASONS: [(&str, &[&str]); 5] = [
    ("not_allowed", &["fable_not_allowed"]),
    ("paused", &["model_paused"]),
    (
        NOT_ON_ACCOUNT,
        &["account_model_unavailable", "model_unsupported"],
    ),
    (
        "no_room",
        &[
            "vendor_limit_reached",
            "no_room",
            "reserve_reached",
            "new_worker_room",
            "high_risk_margin",
        ],
    ),
    ("overloaded", &[OVERLOADED]),
];
const NOT_ON_ACCOUNT: &str = "not_on_account";

/// The models of a new session that the core opened by itself, and why it left the old one.
/// `None`: a person asked for the session, the model is the same, or the old one has no name.
pub(super) fn of_handover(store: &Store, id: &str) -> Result<Option<serde_json::Value>> {
    let Some(row) = store.handover(id).map_err(store_failure)? else {
        return Ok(None);
    };
    let op = Uuid::parse_str(&row.id).map_err(|_| super::super::internal())?;
    // The core's own choice has the ID of the replacement, a person's that of their request.
    let decision = store.pick_decision_for_op(op).map_err(store_failure)?;
    if decision.is_none() && row.op_id != row.id {
        return Ok(None);
    }
    let (from, to) = (&row.request.from, &row.request.to);
    let (Some(old), Some(new)) = (&from.model, &to.model) else {
        return Ok(None);
    };
    if pick::may_be_one_model((from.client, old), (to.client, new)) {
        return Ok(None);
    }
    let mut change = json!({"from": old, "to": new});
    if let Some(reason) = decision.and_then(|made| reason(&made, from, old, to)) {
        change["reason"] = json!(reason);
    }
    Ok(Some(change))
}

/// What kept the old model off the account that the role went to.
fn reason(
    decision: &DecisionRecord,
    from: &HandoverSide,
    old: &str,
    to: &HandoverSide,
) -> Option<&'static str> {
    // A return to the agent's own model says nothing against the one it leaves.
    if decision.intent != IntentLabel::Retry {
        return None;
    }
    if from.client != to.client {
        // The picker weighs a model with its own client only. These two run one maker's models.
        let maker = vendor(from.client, Some(old));
        let single = matches!(to.client, AccountClient::ClaudeCode | AccountClient::Codex);
        let foreign = maker != TaskVendor::Unknown && maker != vendor(to.client, None);
        return (single && foreign).then_some(NOT_ON_ACCOUNT);
    }
    let blocked = |codes: &[&str]| {
        (decision.considered.iter())
            .filter(|row| {
                row.tuple.client == from.client
                    && row.tuple.model == old
                    && row.account_id == to.account_id
            })
            .flat_map(|row| &row.blockers)
            .any(|blocker| codes.contains(&blocker.reason.as_str()))
    };
    (REASONS.iter())
        .find(|(_, codes)| blocked(codes))
        .map(|(said, _)| *said)
}

#[cfg(test)]
mod tests {
    use super::*;
    use AccountClient::{Antigravity, ClaudeCode, Codex, OpenCode2, QwenCode};

    const FABLE: &str = "claude-fable-5-2";
    const OPUS: &str = "claude-opus-5-6";
    const NEON: &str = "gemini-4-neon-high";

    /// A choice of the core that weighed `model` on the account "there".
    fn made(intent: &str, client: AccountClient, model: &str, blockers: &[&str]) -> DecisionRecord {
        let blockers: Vec<_> = (blockers.iter())
            .map(|reason| json!({"reason":reason, "lifts":"never"}))
            .collect();
        let considered = json!([{
            "kind":"implementation", "tuple":{"client":client, "model":model, "effort":null},
            "tier":0, "effort":null, "launch_effort":null, "account_id":"there",
            "pool":"primary", "session":"new", "blockers":blockers, "windows":[],
            "read_at":null, "gates":[], "pace":[], "reserve":null,
        }]);
        serde_json::from_value(json!({
            "decision_id":Uuid::now_v7(), "at":"2026-12-24T10:00:00.000Z",
            "op_id":Uuid::now_v7(), "actor":{"kind":"core"}, "project_id":"project",
            "worktree_id":null, "role_id":"role", "task_id":null, "subject":null,
            "intent":intent, "parent_id":null, "assignment":{"method":"rule"},
            "requested_kind":null, "effective_kind":null, "risk":null, "needs":[],
            "policy":{"policy":"release", "engine":1}, "hold_revision":0, "plan_revision":0,
            "journal_revision":null, "exception_id":null,
            "result":{"kind":"refused", "code":"no_account", "retry_at":null},
            "considered":considered, "excluded_makers":[],
        }))
        .unwrap()
    }

    fn side(client: AccountClient, model: &str, account: &str) -> HandoverSide {
        HandoverSide {
            local: None,
            client,
            model: Some(model.into()),
            effort: None,
            account_id: Some(account.into()),
            session_id: None,
        }
    }

    /// The reason a person reads for `old`, when the role went to `account` of the client `to`.
    fn said(
        decision: &DecisionRecord,
        (client, old): (AccountClient, &str),
        (to, account): (AccountClient, &str),
    ) -> Option<&'static str> {
        let from = side(client, old, "here");
        reason(decision, &from, old, &side(to, "another-model", account))
    }

    /// Event: a role leaves a model that the new account lacks, has no limit for, or that is
    /// overloaded. Only a reason of that model on that account is said, and the first of several.
    #[test]
    fn the_reason_is_of_the_old_model_on_the_account_the_role_went_to() {
        for (blockers, expected) in [
            (&["account_model_unavailable"][..], Some("not_on_account")),
            (&["model_unsupported"], Some("not_on_account")),
            (&["vendor_limit_reached"], Some("no_room")),
            (&["no_room"], Some("no_room")),
            (&["reserve_reached"], Some("no_room")),
            (&["new_worker_room"], Some("no_room")),
            (&["high_risk_margin"], Some("no_room")),
            (&["capacity_block"], Some("overloaded")),
            (&["capacity_block", "no_room"], Some("no_room")),
            (
                &["no_room", "model_paused", "fable_not_allowed"],
                Some("not_allowed"),
            ),
            (&["limits_unknown"], None),
            (&[], None),
        ] {
            let decision = made("retry", Antigravity, NEON, blockers);
            let old = (Antigravity, NEON);
            let there = said(&decision, old, (Antigravity, "there"));
            assert_eq!(there, expected, "{blockers:?}");
            // Neither another account nor another model answers for it.
            assert_eq!(said(&decision, old, (Antigravity, "elsewhere")), None);
            let other = (Antigravity, "gemini-4-hydrogen-low");
            assert_eq!(said(&decision, other, (Antigravity, "there")), None);
        }
    }

    /// Event: a role goes on with another client. "Not on this account" is said only where the
    /// client runs one maker's models and the old one is another's.
    #[test]
    fn another_client_lacks_only_the_models_of_other_makers() {
        let decision = made("retry", Codex, "gpt-6.2-sol", &[]);
        for (old, to, expected) in [
            ((ClaudeCode, FABLE), Codex, Some("not_on_account")),
            ((ClaudeCode, "opus"), Codex, Some("not_on_account")),
            ((Antigravity, NEON), ClaudeCode, Some("not_on_account")),
            // Claude Code has the model that ran in Antigravity.
            ((Antigravity, "claude-opus-5-6-high"), ClaudeCode, None),
            ((ClaudeCode, FABLE), Antigravity, None),
            ((ClaudeCode, FABLE), QwenCode, None),
            ((ClaudeCode, FABLE), OpenCode2, None),
            // Nobody knows whose model this is.
            ((OpenCode2, "house/own-model"), ClaudeCode, None),
        ] {
            assert_eq!(
                said(&decision, old, (to, "there")),
                expected,
                "{old:?} {to:?}"
            );
        }
    }

    /// Event: the limit of the agent's own account resets, and the plan brings it back to its own
    /// model. The one it leaves was good enough, whatever stands beside it.
    #[test]
    fn a_return_to_the_agents_own_model_has_no_reason() {
        let decision = made("new", Antigravity, NEON, &["model_paused"]);
        assert_eq!(
            said(&decision, (Antigravity, NEON), (Antigravity, "there")),
            None
        );
        assert_eq!(
            said(&decision, (Antigravity, NEON), (ClaudeCode, "there")),
            None
        );
    }

    /// Event: a role on `opus` goes on with Claude Opus 5.6. "Changed the model from Claude Opus
    /// to Claude Opus 5.6" would tell of a change that nobody knows of.
    #[test]
    fn two_names_of_one_model_are_no_change() {
        for (old, new, one) in [
            ((ClaudeCode, OPUS), (ClaudeCode, OPUS), true),
            ((ClaudeCode, "opus"), (ClaudeCode, OPUS), true),
            ((ClaudeCode, OPUS), (ClaudeCode, "opus"), true),
            ((ClaudeCode, "opus[1m]"), (ClaudeCode, OPUS), true),
            ((ClaudeCode, "default"), (ClaudeCode, OPUS), true),
            (
                (ClaudeCode, "opusplan"),
                (ClaudeCode, "claude-sonnet-5-5"),
                true,
            ),
            (
                (Antigravity, NEON),
                (Antigravity, "gemini-4-neon-low"),
                true,
            ),
            (
                (ClaudeCode, OPUS),
                (Antigravity, "claude-opus-5-6-high"),
                true,
            ),
            ((ClaudeCode, FABLE), (ClaudeCode, OPUS), false),
            ((ClaudeCode, "fable"), (ClaudeCode, OPUS), false),
            ((ClaudeCode, "claude-opus-5-5"), (ClaudeCode, OPUS), false),
            ((ClaudeCode, OPUS), (Codex, "gpt-6.2-sol"), false),
            (
                (Antigravity, NEON),
                (Antigravity, "gemini-4-hydrogen-high"),
                false,
            ),
        ] {
            assert_eq!(pick::may_be_one_model(old, new), one, "{old:?} {new:?}");
        }
    }
}
