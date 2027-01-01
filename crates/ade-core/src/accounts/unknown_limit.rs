//! Consent for a single launch when a subscription's vendor limit is unknown.

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    ipc::{Receipt, error, internal},
    store::{AccountRecord, Store, hash_arguments},
    supervisor::now,
    wire::{
        JsonObject,
        accounts::{AccountClient, Payer},
        agents::ConfirmUnknownLimit,
        common::{Error, ErrorCode, Principal, PrincipalKind},
    },
};

use super::{Service, gate};

pub(crate) const FIELD: &str = "confirm_unknown_limit";
pub(crate) const POINTER: &str = "/args/confirm_unknown_limit";

pub(crate) const OFFER_LIFETIME: Duration = Duration::from_secs(300);
const MAX_OFFERS: usize = 128;

#[derive(Default)]
pub(crate) struct Offers(Mutex<HashMap<Uuid, Offer>>);

struct Offer {
    scope: Scope,
    client: AccountClient,
    terms: [u8; 32],
    may_charge: bool,
    threshold_continue: bool,
    claude_token: bool,
    stop: Option<gate::UnansweredStop>,
    expires: Instant,
    operation: Option<Uuid>,
}

#[derive(PartialEq, Eq)]
struct Scope {
    account: Uuid,
    principal: Principal,
    op: String,
    args: [u8; 32],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Press {
    account: Uuid,
    terms: Option<[u8; 32]>,
    pub(crate) threshold_continue: bool,
    /// The offer used a Claude subscription token, as observed or saved when it was issued.
    pub(crate) claude_token: bool,
    /// The stop at a limit after which no answer had come when the question was put.
    pub(crate) stop: Option<gate::UnansweredStop>,
}

impl Press {
    pub(crate) fn agrees(self, service: &Service, row: &AccountRecord) -> bool {
        Uuid::parse_str(&row.account.id).ok() == Some(self.account)
            && self.terms.is_some_and(|shown| {
                terms(service, row).is_some_and(|(current, _)| current == shown)
            })
    }
}

pub(crate) fn retry() -> Error<ErrorCode> {
    error(
        ErrorCode::Conflict,
        "The launch confirmation changed. Ask again before starting",
        true,
        json!({"reason": "unknown_limit_offer_changed"}),
    )
}

pub(crate) fn terms(service: &Service, row: &AccountRecord) -> Option<([u8; 32], bool)> {
    let account = &row.account;
    let antigravity = if account.client == AccountClient::Antigravity {
        gate::antigravity_charge_settings(service, row)
    } else {
        (None, None)
    };
    let (credits, cloud) = antigravity;
    // The warning and the hash describe the same settings read.
    let may_charge = gate::full_limit_may_charge_with(row, || antigravity);
    let shown = json!({
        "label": account.label,
        "client": account.client,
        "payer": match account.payer() {
            Payer::Plan => "plan",
            Payer::Token => "token",
            Payer::Key => "key",
            Payer::Untold => "untold",
        },
        "method": account.sign_in.method,
        "identity": account.sign_in.identity,
        "plan": account.sign_in.plan,
        "overage": account.overage,
        "may_charge_extra": may_charge,
        "antigravity_credits": credits,
        "antigravity_google_cloud": cloud,
    });
    Some((hash_arguments(shown.as_object()?).ok()?, may_charge))
}

impl Scope {
    fn of(receipt: &Receipt, mut args: JsonObject, account: Uuid) -> Option<Self> {
        // The accepted offer supplies the account and possibly its client. Everything else
        // belongs to the original request, including its project, role, generation and session.
        for field in [
            FIELD,
            "account_id",
            "expect_account_id",
            "client",
            "by_plan",
        ] {
            args.remove(field);
        }
        Some(Self {
            account,
            principal: receipt.request.principal.clone(),
            op: receipt.request.op.clone(),
            args: hash_arguments(&args).ok()?,
        })
    }
}

impl Offers {
    /// Only a real owner/phone launch writes a question to the short-lived offer table.
    pub(crate) fn issue(
        &self,
        service: &Service,
        store: &Mutex<Store>,
        receipt: &Receipt,
        args: &impl Serialize,
        mut cause: Error<ErrorCode>,
    ) -> Error<ErrorCode> {
        let Some(question) = cause.details.remove(FIELD).filter(|_| person(receipt)) else {
            return cause;
        };
        let threshold_continue = question["threshold_continue"].as_bool().unwrap_or(false);
        let used_percent = question["used_percent"].as_u64();
        let Some(account) = cause.details.get("account_id").and_then(Value::as_str) else {
            return cause;
        };
        let (Ok(id), Some(args)) = (Uuid::parse_str(account), arguments(args)) else {
            return cause;
        };
        let Some(scope) = Scope::of(receipt, args, id) else {
            return cause;
        };
        let store = store.lock().expect("store poisoned");
        let Ok(Some(row)) = store.account(account) else {
            return cause;
        };
        if gate::full_limit_key(service, &row) {
            return cause;
        }
        let Some((terms, may_charge)) = terms(service, &row) else {
            return cause;
        };
        let gates = gate::Gates::PressedWithUnknown;
        let Ok(stop) = gate::unanswered_stop(service, &store, &row, now(), gates) else {
            return cause;
        };
        let issued = Uuid::now_v7();
        {
            let at = Instant::now();
            let mut offers = self.0.lock().expect("limit offers poisoned");
            offers.retain(|_, offer| offer.expires > at);
            if offers.len() >= MAX_OFFERS
                && let Some(oldest) = offers
                    .iter()
                    .min_by_key(|(_, offer)| offer.expires)
                    .map(|(id, _)| *id)
            {
                offers.remove(&oldest);
            }
            offers.insert(
                issued,
                Offer {
                    scope,
                    client: row.account.client,
                    terms,
                    may_charge,
                    threshold_continue,
                    claude_token: row.account.client == AccountClient::ClaudeCode
                        && service.signed_in_by_token(&row),
                    stop,
                    expires: at + OFFER_LIFETIME,
                    operation: None,
                },
            );
        }
        cause
            .details
            .insert("client".into(), json!(row.account.client));
        let mut offer = json!({
            "offer_id": issued,
            "account_name": row.account.label,
            "may_charge_extra": may_charge,
        });
        if let Some(percent) = used_percent {
            offer["used_percent"] = json!(percent);
        }
        cause.details.insert(FIELD.into(), offer);
        cause
    }

    /// Every question that stands was put too long ago.
    #[cfg(test)]
    pub(crate) fn test_expire(&self) {
        let at = Instant::now();
        for offer in self.0.lock().expect("limit offers poisoned").values_mut() {
            offer.expires = at;
        }
    }

    /// Claim for one operation ID. Retries with that same ID still go through the normal
    /// operation receipt, so a repeated response cannot spawn a second process.
    pub(crate) fn claim(
        &self,
        receipt: &Receipt,
        args: &impl Serialize,
        confirmation: &ConfirmUnknownLimit,
    ) -> Result<Press, Error<ErrorCode>> {
        if !person(receipt) {
            return Err(error(
                ErrorCode::PermissionDenied,
                "Only the owner can confirm a start with an unknown limit",
                false,
                json!({"reason": "owner_only", "pointer": POINTER}),
            ));
        }
        let args = arguments(args).ok_or_else(internal)?;
        let expected = args.get("expect_account_id").and_then(Value::as_str);
        let account = expected
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or_else(|| invalid("/args/expect_account_id"))?;
        if args
            .get("account_id")
            .and_then(Value::as_str)
            .is_some_and(|id| Some(id) != expected)
        {
            return Err(invalid("/args/expect_account_id"));
        }
        let client = args.get("client").cloned();
        let expected_only = args.get("account_id").is_none_or(Value::is_null);
        let scope = Scope::of(receipt, args, account).ok_or_else(internal)?;
        let operation = receipt.request.op_id;
        let mut offers = self.0.lock().expect("limit offers poisoned");
        let offer = offers.get_mut(&confirmation.offer_id).filter(|offer| {
            offer.expires > Instant::now()
                && offer.scope == scope
                && offer.operation.is_none_or(|op| op == operation)
                && offer.may_charge == confirmation.confirm_extra_charge
                && (!offer.threshold_continue || expected_only)
                && client.is_none_or(|client| client == json!(offer.client))
        });
        if let Some(offer) = offer {
            offer.operation = Some(operation);
            return Ok(Press {
                account,
                terms: Some(offer.terms),
                threshold_continue: offer.threshold_continue,
                claude_token: offer.claude_token,
                stop: offer.stop,
            });
        }
        Ok(Press {
            account,
            terms: None,
            threshold_continue: false,
            claude_token: false,
            stop: None,
        })
    }
}

fn arguments(args: &impl Serialize) -> Option<JsonObject> {
    match serde_json::to_value(args).ok()? {
        Value::Object(args) => Some(args),
        _ => None,
    }
}

fn person(receipt: &Receipt) -> bool {
    matches!(
        receipt.request.principal.kind,
        PrincipalKind::Owner | PrincipalKind::Phone
    )
}

pub(crate) fn invalid(at: &str) -> Error<ErrorCode> {
    error(
        ErrorCode::InvalidArgument,
        "Invalid launch confirmation",
        false,
        json!({"at": at}),
    )
}
