use std::{collections::HashMap, sync::LazyLock};

static TITLES: LazyLock<HashMap<String, String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../ui/src/team/role-titles.json"))
        .expect("built-in role titles")
});

/// The saved role title stays as entered. An exact former default reads in English.
pub(crate) fn shown(title: &str) -> &str {
    TITLES.get(title).map_or(title, String::as_str)
}
