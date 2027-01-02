//! Settings metadata shared by the core, CLI and Settings screen.

use crate::lan::records::Unreadable;
use crate::runtime_packages::vllm::memory::KeptFree;
pub(crate) use crate::wire::settings::{Definition, NotYet, Scope};
use ade_platform::Paths;
use serde_json::{Map, Value};
use std::sync::LazyLock;

pub(crate) static REGISTRY: LazyLock<Vec<Definition>> = LazyLock::new(|| {
    let mut registry: Vec<Definition> =
        serde_json::from_str(include_str!("settings/registry.json"))
            .expect("valid settings registry");
    let schema: Value = serde_json::from_str(include_str!(
        "../../../contracts/core-ipc/common.schema.json"
    ))
    .expect("valid common schema");
    let languages = schema["$defs"]["AnswerLanguage"]["enum"]
        .as_array()
        .expect("explicit answer languages");
    for setting in &mut registry {
        if setting.id == DOCUMENT_LANGUAGE {
            setting.allowed = Value::Array(languages.clone());
        } else if setting.id == PROJECT_DOCUMENT_LANGUAGE {
            let mut choices = vec![Value::from(DOCUMENT_LANGUAGE_INHERIT)];
            choices.extend(languages.iter().cloned());
            setting.allowed = Value::Array(choices);
        }
    }
    registry
});

pub(crate) const CLEANUP_MODE: &str = "worktree_cleanup";
pub(crate) const CLEANUP_DAYS: &str = "worktree_cleanup_days";
pub(crate) const CLEANUP_PROJECT_MODE: &str = "worktree_cleanup_project";
pub(crate) const DOCUMENT_LANGUAGE: &str = "document_language";
pub(crate) const PROJECT_DOCUMENT_LANGUAGE: &str = "project_document_language";
pub(crate) const DOCUMENT_LANGUAGE_INHERIT: &str = "inherit";
pub(crate) const GPU_KEPT_FREE_WITH_SCREEN: &str = "gpu_kept_free_with_screen_gib";
pub(crate) const GPU_KEPT_FREE_WITHOUT_SCREEN: &str = "gpu_kept_free_without_screen_gib";

/// What a card launch keeps free at the start, from the two settings of local-engines.md 11.4 in
/// the preferences of the core's state folder. Blocking: it reads that file once. A value that
/// cannot be read counts as the default, and so does a file that cannot be read.
pub(crate) fn gpu_kept_free(paths: &dyn Paths) -> KeptFree {
    let preferences = kept_free_preferences(paths).unwrap_or_default();
    let defaults = KeptFree::default();
    let bytes = |id: &str, default: u64| {
        saved_kept_free_gib(&preferences, id).map_or(default, |gib| gib * KeptFree::GIB)
    };
    KeptFree {
        with_screen: bytes(GPU_KEPT_FREE_WITH_SCREEN, defaults.with_screen),
        without_screen: bytes(GPU_KEPT_FREE_WITHOUT_SCREEN, defaults.without_screen),
    }
}

/// The saved value of one kept-free setting in GiB, read as a launch reads it, so that
/// `settings.get` answers what the next launch takes (local-engines.md 11.4). `None` when no value
/// that the registry accepts is saved: the default holds. Blocking: it reads the preferences file.
/// Errors: `Unreadable` when the file exists and cannot be read.
pub(crate) fn kept_free_gib(paths: &dyn Paths, id: &str) -> Result<Option<u64>, Unreadable> {
    kept_free_preferences(paths).map(|preferences| preferences.get(id).and_then(Value::as_u64))
}

fn kept_free_preferences(paths: &dyn Paths) -> Result<Map<String, Value>, Unreadable> {
    crate::lan::records::read(&paths.dirs().state.join(PREFERENCES_FILE))
        .map(Option::unwrap_or_default)
}

fn saved_kept_free_gib(preferences: &Map<String, Value>, id: &str) -> Option<u64> {
    preferences
        .get(id)
        .filter(|value| definition(id).is_some_and(|setting| setting.accepts(value)))
        .and_then(Value::as_u64)
}

/// The preferences of the registry's app settings, in the core's state folder (core-ipc 20).
pub(crate) const PREFERENCES_FILE: &str = "ui-settings.json";

pub(crate) fn definition(id: &str) -> Option<&'static Definition> {
    REGISTRY.iter().find(|entry| entry.id == id)
}

impl Definition {
    /// The value that only some systems take, with the words for the others (core-ipc 4.4.9). The
    /// computer's cleanup mode says it for the project's as well.
    pub(crate) fn not_yet(&self, value: &Value) -> Option<&'static NotYet> {
        if ![CLEANUP_MODE, CLEANUP_PROJECT_MODE].contains(&self.id.as_str()) {
            return None;
        }
        definition(CLEANUP_MODE)?
            .not_yet
            .as_ref()
            .filter(|not_yet| not_yet.value == *value)
    }

    /// The setting as a system takes it that cannot do its `not_yet`.
    pub(crate) fn without_not_yet(&self) -> Self {
        let mut setting = self.clone();
        if let Some(values) = setting.allowed.as_array_mut() {
            values.retain(|value| self.not_yet(value).is_none());
        }
        setting
    }

    pub(crate) fn accepts(&self, value: &Value) -> bool {
        match self.kind.as_str() {
            "boolean" | "choice" => self
                .allowed
                .as_array()
                .is_some_and(|choices| choices.contains(value)),
            "integer" => value.as_i64().is_some_and(|number| {
                self.allowed["min"].as_i64().unwrap() <= number
                    && number <= self.allowed["max"].as_i64().unwrap()
            }),
            "path" => value.as_str().is_some_and(|path| !path.trim().is_empty()),
            "path_list" => value.as_array().is_some_and(|paths| {
                paths
                    .iter()
                    .all(|path| path.as_str().is_some_and(|path| !path.trim().is_empty()))
            }),
            "optional_path" => {
                value.is_null() || value.as_str().is_some_and(|path| !path.trim().is_empty())
            }
            _ => false,
        }
    }

    pub(crate) fn expected(&self) -> String {
        match self.kind.as_str() {
            "boolean" => "true or false".into(),
            "choice" => self
                .allowed
                .as_array()
                .expect("choices in registry")
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", "),
            "integer" => format!(
                "an integer from {} to {}",
                self.allowed["min"], self.allowed["max"]
            ),
            "path" => "an existing writable absolute folder or a path starting with ~/".into(),
            "path_list" => "an ordered list of file paths".into(),
            "optional_path" => "a path or null".into(),
            _ => "an action in Settings".into(),
        }
    }
}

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

    #[test]
    fn managed_owner_settings_explain_their_guard() {
        for id in [
            "accounts",
            "project_accounts",
            "project_overage",
            "task_policy",
        ] {
            let setting = definition(id).expect("registered setting");
            assert_eq!(
                setting.guard, "owner_only",
                "{id} guard in settings explain"
            );
        }
    }
}
