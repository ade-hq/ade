//! The remote family (core IPC §4.8, `remote.schema.json`): ADE through our relay.

use serde::{Deserialize, Serialize};

use super::{
    common::{Timestamp, Uuid7},
    envelope::Success,
};

/// Exactly one of `secret` and `code` (the schema's `oneOf`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub name: String,
}

wire_enum!(EndpointState {
    Off,
    Connecting,
    Online,
    Failed
});

wire_enum!(EndpointFailure {
    KeyUnavailable,
    OsError
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offer {
    pub link: String,
    pub qr: Vec<String>,
    pub expires_at: Timestamp,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub code: Option<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub code_expires_at: Option<Timestamp>,
    pub attempts_left: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusResult {
    pub state: EndpointState,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub endpoint_id: Option<String>,
    pub relay_url: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub failure: Option<EndpointFailure>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub pairing: Option<Offer>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairResult {
    pub device_id: Uuid7,
}

pub type StatusResponse = Success<StatusResult>;
pub type PairingOfferResponse = Success<Offer>;
pub type PairResponse = Success<PairResult>;
