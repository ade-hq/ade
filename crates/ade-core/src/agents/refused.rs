//! Why an adapter refuses a launch, where the person can set it right.

use std::{error::Error, fmt, io};

#[derive(Debug)]
pub(crate) enum Refused {
    /// The client is below the version that can resume a session, or its version is unknown.
    ClientTooOld,
    /// The client's settings switch its hooks off, and no session is confirmed without them.
    HooksDisabled,
    /// What in the person's own settings would lead a subscription to a key or to Google Cloud
    /// (adapters.md 4.5 "Provider").
    BillingRoute(&'static str),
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
            Self::BillingRoute(route) => write!(
                f,
                "Antigravity subscription launch refused: the owner's settings set {route}, and \
                 this agy version cannot override it; update agy to 1.5.32 or later, or remove the \
                 setting"
            ),
        }
    }
}

impl Error for Refused {}
