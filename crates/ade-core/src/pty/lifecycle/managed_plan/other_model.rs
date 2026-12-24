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
