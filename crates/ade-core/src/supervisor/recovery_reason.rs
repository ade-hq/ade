//! The codes written when an unattended recovery closes.

use crate::wire::agents::{RecoveryChargeGroup, RecoverySuccessorCharges};

const SUCCESSOR_CHARGES: &str = "successor_charges";

macro_rules! reasons {
    (
        failed { $($failed:ident => $failed_code:literal),+ $(,)? }
        cancelled { $($cancelled:ident => $cancelled_code:literal),+ $(,)? }
    ) => {
        #[derive(Clone)]
        pub(crate) enum RecoveryEndReason {
            $($failed,)+
            $($cancelled,)+
            /// A different account would need the owner to decide about charges.
            SuccessorCharges(RecoverySuccessorCharges),
            /// An unhandled launch or preflight error, kept for diagnostics.
            Forwarded(String),
        }

        impl RecoveryEndReason {
            pub(crate) fn code(&self) -> &str {
                match self {
                    $(Self::$failed => $failed_code,)+
                    $(Self::$cancelled => $cancelled_code,)+
                    Self::Forwarded(code) => code,
                    Self::SuccessorCharges(_) => SUCCESSOR_CHARGES,
                }
            }

            /// The named reasons and whether they send a failure notice.
            #[cfg(test)]
            pub(crate) const NAMED: &[(Self, bool)] = &[
                $((Self::$failed, true),)+
                $((Self::$cancelled, false),)+
            ];

            /// Read the code passed up by a launch or preflight error.
            pub(crate) fn from_error_code(code: &str) -> Self {
                match code {
                    $($failed_code => Self::$failed,)+
                    $($cancelled_code => Self::$cancelled,)+
                    _ => Self::Forwarded(code.to_owned()),
                }
            }
        }
    };
}

reasons! {
    failed {
        Attempts => "attempts",
        Deadline => "deadline",
        NoEvidence => "no_evidence",
        ProjectPaused => "project_paused",
        InvalidPickPolicy => "invalid_pick_policy",
        OpenCodeModelNotChosen => "opencode_model_not_chosen",
        OpenCodeModelNotFound => "opencode_model_not_found",
        OpenCodeModelNotConfirmed => "opencode_model_not_confirmed",
        OpenCodeContentUnreadable => "opencode_content_unreadable",
        CrashBudget => "crash_budget",
        PossibleSurvivors => "possible_survivors",
        SessionOpen => "session_open",
        Unverified => "unverified",
        BindingChanged => "binding_changed",
        NotResumable => "not_resumable",
        UnsupportedResume => "unsupported_resume",
        NoAccount => "no_account",
        AccountPolicy => "account_policy",
        AccountRemoved => "account_removed",
        Metered => "metered",
        ExtraChargesUnchecked => "extra_charges_unchecked",
        SignIn => "sign_in",
        Checkout => "checkout",
        IdentityMismatch => "identity_mismatch",
        BillingRoute => "billing_route",
        Home => "home",
        LeaseHeld => "lease_held",
        ClientNotInstalled => "client_not_installed",
    }
    cancelled {
        Stopped => "stopped",
        Removed => "removed",
        Reaped => "reaped",
        Superseded => "superseded",
        AuthorityChanged => "authority_changed",
        PolicyOff => "policy_off",
        OutsideAuthority => "outside_authority",
        CoreRestart => "core_restart",
        Ended => "ended",
        PolicyRemoved => "policy_removed",
        RoleRemoved => "role_removed",
        TabMissing => "tab_missing",
    }
}

impl RecoverySuccessorCharges {
    pub(crate) fn from_names(possible: Vec<String>, unchecked: Vec<String>) -> Option<Self> {
        if possible.is_empty() && unchecked.is_empty() {
            return None;
        }
        let bound = if possible.is_empty() || unchecked.is_empty() {
            2
        } else {
            1
        };
        let group = |mut names: Vec<String>| {
            let more = u32::try_from(names.len().saturating_sub(bound)).unwrap_or(u32::MAX);
            names.truncate(bound);
            RecoveryChargeGroup { names, more }
        };
        Some(Self {
            possible: group(possible),
            unchecked: group(unchecked),
        })
    }

    pub(crate) fn stored_reason(&self) -> String {
        format!(
            "{SUCCESSOR_CHARGES}:{}",
            serde_json::to_string(self).expect("serialize charge names")
        )
    }

    pub(crate) fn from_stored_reason(reason: Option<&str>) -> Option<Self> {
        let (code, data) = reason?.split_once(':')?;
        if code != SUCCESSOR_CHARGES {
            return None;
        }
        serde_json::from_str(data).ok()
    }

    pub(crate) fn display_reason() -> &'static str {
        SUCCESSOR_CHARGES
    }
}

/// The old conversation could not be started on the subscription, so recovery began a new one.
#[derive(Clone, Copy)]
pub(crate) enum FreshAfterBilling {
    WithContext,
    WithoutContext,
}

impl FreshAfterBilling {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::WithContext => "fresh_after_billing_with_context",
            Self::WithoutContext => "fresh_after_billing_without_context",
        }
    }

    pub(crate) fn from_reason(reason: Option<&str>) -> Option<Self> {
        [Self::WithContext, Self::WithoutContext]
            .into_iter()
            .find(|outcome| Some(outcome.code()) == reason)
    }

    pub(crate) fn english(self) -> &'static str {
        match self {
            Self::WithContext => {
                "The previous conversation was not continued: it could not be confirmed that a subscription pays for it. A new session was started and given the context. The previous one is kept."
            }
            Self::WithoutContext => {
                "The previous conversation was not continued: it could not be confirmed that a subscription pays for it. A new session was started without the context. The previous one is kept."
            }
        }
    }

    pub(crate) fn russian(self) -> &'static str {
        match self {
            Self::WithContext => {
                "Прежний разговор не продолжен: не удалось подтвердить, что за него платит подписка. Начата новая сессия, контекст ей передан. Прежний сохранён."
            }
            Self::WithoutContext => {
                "Прежний разговор не продолжен: не удалось подтвердить, что за него платит подписка. Начата новая сессия без контекста. Прежний сохранён."
            }
        }
    }
}
