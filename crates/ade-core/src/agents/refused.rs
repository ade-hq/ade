//! Why an adapter refuses a launch, where the person can set it right.

use std::{error::Error, fmt, io};

use serde::Serialize;

use super::antigravity;

/// A setting of the person's own that would lead an Antigravity subscription to another bill
/// (adapters.md 4.5 "Provider").
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Route {
    /// `modelProvider` in the CLI's `settings.json`.
    ModelProvider,
    /// `userSettings.enableAdc` in `~/.gemini/config/config.json`.
    GoogleCloud,
}

#[derive(Debug)]
pub(crate) enum Refused {
    /// The client is below the version that can resume a session, or its version is unknown.
    ClientTooOld,
    /// The client's settings switch its hooks off, and no session is confirmed without them.
    HooksDisabled,
    /// All that was found, never empty.
    BillingRoute(Vec<Route>),
}

impl Refused {
    pub(crate) fn of(cause: &io::Error) -> Option<&Self> {
        cause.get_ref()?.downcast_ref()
    }
}

impl From<Refused> for io::Error {
    fn from(refused: Refused) -> Self {
        Self::new(io::ErrorKind::Unsupported, refused)
    }
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ClientTooOld => f.write_str("resume requires a supported version"),
            Self::HooksDisabled => f.write_str("resume requires enabled hooks"),
            Self::BillingRoute(routes) => {
                let set: Vec<_> = routes
                    .iter()
                    .map(|route| match route {
                        Route::ModelProvider => "a model provider (modelProvider)",
                        Route::GoogleCloud => "Application Default Credentials (enableAdc)",
                    })
                    .collect();
                write!(
                    f,
                    "Antigravity subscription launch refused: the owner's settings set {}, and \
                     this agy version cannot override that; update agy to {} or later, or remove \
                     what is set",
                    set.join(" and "),
                    antigravity::min_version(),
                )
            }
        }
    }
}

impl Error for Refused {}
