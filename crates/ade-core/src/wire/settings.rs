use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::common::Uuid7;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingArgs {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Uuid7>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetArgs {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<Uuid7>,
    pub value: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    App,
    Project,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Text {
    pub en: String,
    pub ru: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Definition {
    pub id: String,
    pub section: String,
    pub scope: Scope,
    pub kind: String,
    pub default: Value,
    pub allowed: Value,
    pub label: Text,
    pub description: Text,
    pub effect: Text,
    pub restart_required: bool,
    pub guard: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<Text>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub managed_in: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct SettingsListResult {
    pub settings: Vec<Definition>,
}

#[derive(Serialize, Deserialize)]
pub struct SettingResult {
    pub setting: Definition,
    pub value: Value,
    pub configured: bool,
}
