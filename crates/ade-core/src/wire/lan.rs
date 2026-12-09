//! The LAN access family (core IPC §4.7, `lan.schema.json`).

use serde::{Deserialize, Serialize};

use super::{
    common::{Timestamp, Uuid7},
    envelope::Success,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigureArgs {
    pub enabled: bool,
    pub port: u16,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevokeArgs {
    pub device_id: Uuid7,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairArgs {
    pub code: String,
    pub name: String,
}

wire_enum!(ListenerState {
    Off,
    Listening,
    Failed
});

wire_enum!(ListenerFailure {
    NoPrivateAddress,
    PortInUse,
    Unsupported,
    OsError
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pairing {
    pub code: String,
    pub expires_at: Timestamp,
    pub attempts_left: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusResult {
    pub enabled: bool,
    pub port: u16,
    pub state: ListenerState,
    pub urls: Vec<String>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub failure: Option<ListenerFailure>,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub pairing: Option<Pairing>,
}

wire_enum!(DeviceAccess { Lan, Remote });

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub id: Uuid7,
    pub name: String,
    /// `lan`: a browser on the home network with a token; `remote`: an endpoint key through the
    /// relay (core IPC §4.8).
    pub access: DeviceAccess,
    pub paired_at: Timestamp,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub last_seen_at: Option<Timestamp>,
    pub connected: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceListResult {
    pub devices: Vec<Device>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevokeResult {
    pub device_id: Uuid7,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairResult {
    pub device_id: Uuid7,
    pub token: String,
}

pub type StatusResponse = Success<StatusResult>;
pub type ConfigureResponse = Success<StatusResult>;
pub type PairingCodeResponse = Success<Pairing>;
pub type DeviceListResponse = Success<DeviceListResult>;
pub type RevokeResponse = Success<RevokeResult>;
pub type PairResponse = Success<PairResult>;
