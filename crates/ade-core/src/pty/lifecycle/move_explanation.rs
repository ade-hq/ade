//! The reason we show is chosen from the same attempt as its billing evidence.
use serde_json::Value;

use crate::{
    accounts::billing_route::AntigravityRefusal,
    pick::{OVERLOADED, SlowReason},
    store::{MoveBilling, MoveSkipBilling},
    wire::accounts::{
        AccountClient, AccountMoveSkip, MoveSkipExplanation as Shown, MoveSkipReason as Skip,
    },
};

pub(super) fn from_candidates(
    items: &[Value],
    account: &str,
    billing: &MoveBilling,
) -> Option<Shown> {
    let billing = billing.get(account).copied();
    items
        .iter()
        .filter(|item| item["account_id"] == account)
        .filter_map(|item| item["reasons"].as_array())
        .flat_map(|reasons| {
            let wrong_model = reasons.iter().any(|reason| {
                matches!(
                    reason.as_str(),
                    Some("model_unsupported" | "account_model_unavailable")
                )
            });
            reasons
                .iter()
                .filter_map(Value::as_str)
                .filter_map(move |reason| {
                    let shown = from_blocker(reason, billing)?;
                    (!wrong_model
                        || !matches!(
                            shown,
                            Shown::ReadingFull | Shown::ReadingUnknown | Shown::ModelOverloaded
                        ))
                    .then_some(shown)
                })
        })
        .chain(billing.and_then(|fact| match fact {
            MoveSkipBilling::Antigravity(refusal) => antigravity(refusal),
            _ => None,
        }))
        .min()
}

fn antigravity(refusal: AntigravityRefusal) -> Option<Shown> {
    use AntigravityRefusal::*;

    Some(match refusal {
        Key => Shown::PaidKey {
            client: AccountClient::Antigravity,
        },
        ExtraCharges => Shown::PossibleOverage,
        GoogleCloud => Shown::AntigravityAdc,
        Settings => Shown::AntigravitySettings,
        VersionTooOld => Shown::AntigravityVersion,
        Version | SubscriptionUnverified => Shown::BillingRouteUnknown,
        Limit | Ceiling => Shown::ReadingFull,
        SignInChanged => return None,
    })
}

pub(super) fn from_blocker(reason: &str, billing: Option<MoveSkipBilling>) -> Option<Shown> {
    Some(match reason {
        "home_missing" | "home_changed" => Shown::Home,
        "signed_out" | "expired" => Shown::SignedOut,
        "account_held" => Shown::AccountHeld,
        "paid_key" | "billing_unverified" | "antigravity_subscription_unverified" => {
            match billing {
                Some(MoveSkipBilling::Key(client)) => Shown::PaidKey { client },
                Some(MoveSkipBilling::Antigravity(refusal)) => return antigravity(refusal),
                _ => Shown::BillingRouteUnknown,
            }
        }
        "metered" => match billing {
            Some(MoveSkipBilling::Key(client)) => Shown::PaidKey { client },
            Some(MoveSkipBilling::PossibleOverage) => Shown::PossibleOverage,
            Some(MoveSkipBilling::UncheckedOverage) => Shown::UncheckedOverage,
            Some(MoveSkipBilling::Antigravity(refusal)) => return antigravity(refusal),
            None => Shown::Metered,
        },
        "antigravity_adc" => Shown::AntigravityAdc,
        "antigravity_settings" => Shown::AntigravitySettings,
        "antigravity_version" => Shown::AntigravityVersion,
        "codex_trust_pending" => Shown::CodexTrustPending,
        "stopped_at_limit" => Shown::LeftOnLimit,
        "vendor_limit_reached"
        | "share_reached"
        | "ceiling_reached"
        | "overflow_maximum_exceeded" => Shown::ReadingFull,
        "limits_unknown"
        | "vendor_limit_unknown"
        | "share_unknown"
        | "ceiling_unknown"
        | "overflow_maximum_unknown" => Shown::ReadingUnknown,
        reason if SlowReason::blocks(reason) => Shown::Slowed,
        OVERLOADED => Shown::ModelOverloaded,
        "model_paused" => Shown::ModelPaused,
        "model_unsupported" | "account_model_unavailable" => Shown::ModelUnavailable,
        _ => return None,
    })
}

/// Keep the existing reason when it already explains the refusal. In particular its
/// date and details (asked, unanswered and client version) remain the display fallback.
pub(super) fn distinct(shown: Option<Shown>, skip: Skip) -> Option<Shown> {
    shown.filter(|shown| {
        !matches!(
            (shown, skip),
            (Shown::Home, Skip::Home)
                | (Shown::SignedOut, Skip::SignedOut)
                | (Shown::AccountHeld, Skip::AccountHeld)
                | (Shown::BillingRouteUnknown, Skip::BillingRouteUnknown)
                | (Shown::CodexTrustPending, Skip::CodexTrustPending)
                | (Shown::LeftOnLimit, Skip::LeftOnLimit)
                | (Shown::ReadingFull, Skip::ReadingFull)
                | (Shown::ReadingUnknown, Skip::ReadingUnknown)
                | (Shown::Slowed, Skip::Slowed)
                | (Shown::ModelOverloaded, Skip::ModelOverloaded)
        )
    })
}

/// Keys named by the move's final billing check are part of the same evidence.
pub(super) fn apply_known_keys(
    skipped: &mut [AccountMoveSkip],
    keys: &super::managed_plan::kept_off::NamedKeys,
) {
    for skip in skipped {
        if let Some(&client) = keys.get(&skip.account_id) {
            let previous = skip.explanation.or(match skip.reason {
                Skip::Home => Some(Shown::Home),
                Skip::SignedOut => Some(Shown::SignedOut),
                Skip::AccountHeld => Some(Shown::AccountHeld),
                _ => None,
            });
            let key = Shown::PaidKey { client };
            skip.explanation = Some(previous.map_or(key, |shown| shown.min(key)));
        }
    }
}
