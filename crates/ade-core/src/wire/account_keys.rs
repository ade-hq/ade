//! Wire types for a person's own Claude Code or Codex API key.

use ade_platform::SecretValue;
use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::Value;
use subtle::ConstantTimeEq;

use super::{
    JsonObject,
    accounts::{Account, AccountClient, AccountModelOption, ModelCatalogError, Payer},
    common::{Timestamp, Uuid7},
};

pub(crate) const ADD: &str = "account.key_add";
pub(crate) const REPLACE: &str = "account.key_replace";

pub(crate) fn accepts_key(op: &str) -> bool {
    matches!(op, ADD | REPLACE)
}

/// These are the request fields kept after decoding and used for the receipt.
pub(crate) fn public_arguments(op: &str, args: &JsonObject) -> JsonObject {
    let fields: &[&str] = if op == ADD {
        &["client", "label"]
    } else {
        &["account_id"]
    };
    let submitted = args.get("key").and_then(Value::as_str);
    fields
        .iter()
        .filter_map(|&name| {
            let value = args.get(name)?.as_str()?;
            if name == "label"
                && submitted.is_some_and(|key| !key.is_empty() && value.contains(key))
            {
                return None;
            }
            Some((name.into(), Value::String(value.into())))
        })
        .collect()
}

/// The request can be decoded from the wire. Internal serializers omit its key.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct KeyAddArgs {
    pub client: AccountClient,
    #[serde(skip_serializing)]
    pub key: SubmittedKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct KeyReplaceArgs {
    pub account_id: Uuid7,
    #[serde(skip_serializing)]
    pub key: SubmittedKey,
}

#[derive(Debug)]
pub struct SubmittedKey(SecretValue);

impl SubmittedKey {
    pub(crate) fn value(&self) -> &SecretValue {
        &self.0
    }
}

impl Clone for SubmittedKey {
    fn clone(&self) -> Self {
        let value = SecretValue::new(self.0.expose().to_vec()).expect("key fits the size bound");
        Self(value)
    }
}

impl PartialEq for SubmittedKey {
    fn eq(&self, other: &Self) -> bool {
        bool::from(self.0.expose().ct_eq(other.0.expose()))
    }
}

impl Eq for SubmittedKey {}

impl<'de> Deserialize<'de> for SubmittedKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let input = String::deserialize(deserializer)?;
        SecretValue::new(input.into_bytes())
            .map(Self)
            .map_err(|_| de::Error::custom("key exceeds the size limit"))
    }
}

wire_enum!(AccountKeyState {
    Stored,
    Missing,
    Locked,
    Rejected
});

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct AccountKey {
    pub state: AccountKeyState,
    pub added_at: Timestamp,
    pub checked_at: Timestamp,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cleanup_pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cleanup_op_id: Option<uuid::Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_key_use: Option<PreviousKeyUse>,
    /// Private system-store entry selected by the committed account row.
    #[serde(skip)]
    pub(crate) slot: Option<uuid::Uuid>,
    /// Local evidence of a repair, private to the key binding.
    #[serde(skip)]
    pub(crate) replaced_at: Option<i64>,
    #[serde(skip)]
    pub(crate) check_requested_at: Option<i64>,
    #[serde(skip)]
    pub(crate) check_accepted_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct PreviousKeyUse {
    pub until: Timestamp,
    pub terminals: Vec<KeyTerminal>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct KeyTerminal {
    pub terminal_id: String,
    pub generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyVendor {
    Anthropic,
    OpenAi,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct PendingKeyAdd {
    pub op_id: uuid::Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor: Option<KeyVendor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct KeyAdded {
    pub account: Account,
    pub payer: Payer,
    pub models: Vec<AccountModelOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models_error: Option<ModelCatalogError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct KeyChecked {
    pub payer: Payer,
    pub models: Vec<AccountModelOption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models_error: Option<ModelCatalogError>,
    pub key: AccountKey,
}
