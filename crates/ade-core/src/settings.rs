//! Settings metadata shared by the core, CLI and Settings screen.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Scope {
    App,
    Project,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Text {
    pub en: String,
    pub ru: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct Definition {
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
}

pub(crate) static REGISTRY: LazyLock<Vec<Definition>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("settings/registry.json")).expect("valid settings registry")
});

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_setting_has_both_descriptions() {
        let mut ids = HashSet::new();
        for setting in REGISTRY.iter() {
            assert!(ids.insert(&setting.id), "duplicate setting {}", setting.id);
            for (language, description) in [
                ("en", &setting.description.en),
                ("ru", &setting.description.ru),
            ] {
                assert!(
                    !description.trim().is_empty(),
                    "{} is missing its {language} description",
                    setting.id
                );
            }
        }
    }
}
