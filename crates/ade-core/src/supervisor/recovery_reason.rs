//! The codes written when an unattended recovery closes.

macro_rules! reasons {
    (
        failed { $($failed:ident => $failed_code:literal),+ $(,)? }
        cancelled { $($cancelled:ident => $cancelled_code:literal),+ $(,)? }
    ) => {
        #[derive(Clone)]
        pub(crate) enum RecoveryEndReason {
            $($failed,)+
            $($cancelled,)+
            /// An unhandled launch or preflight error, kept for diagnostics.
            Forwarded(String),
        }

        impl RecoveryEndReason {
            pub(crate) fn code(&self) -> &str {
                match self {
                    $(Self::$failed => $failed_code,)+
                    $(Self::$cancelled => $cancelled_code,)+
                    Self::Forwarded(code) => code,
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
