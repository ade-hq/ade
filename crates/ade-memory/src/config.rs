//! The bounded reader of a Basic Memory `config.json` (homes.md 1.3, "Basic Memory" row).
//!
//! It keeps the names of the `projects` and each one's `mode`, `auto_update`, `database_backend`,
//! `project_root`, and whether `cloud_api_key` is set (never its value). Of the project paths only
//! those of ADE's own projects (`ade-*`, `memory`) are kept, to check a registration against the
//! folder the owner approved; the path of every other project is dropped as it is read. Every
//! other key, notes and the database content are never kept; the reader never writes.

use std::{
    collections::BTreeMap,
    ffi::OsString,
    fmt,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

use serde::{
    Deserialize, Deserializer,
    de::{IgnoredAny, MapAccess, Visitor},
};

/// The largest `config.json` the reader looks at. A real one is a few kilobytes.
pub const MAX_CONFIG_BYTES: u64 = 1 << 20;

/// The environment a process or a child sees, by name.
pub type EnvMap = std::collections::BTreeMap<OsString, OsString>;

/// This process's environment.
pub fn process_env() -> EnvMap {
    std::env::vars_os().collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectMode {
    Local,
    Cloud,
    /// A value that is neither; not treated as local.
    Other,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigSummary {
    pub projects: BTreeMap<String, ProjectMode>,
    /// The registered folder of ADE's own projects only (`ade-*` and the bundled `memory`). The
    /// path of every other project is dropped as it is read.
    pub project_paths: BTreeMap<String, String>,
    pub auto_update: Option<bool>,
    pub database_backend: Option<String>,
    pub project_root: Option<String>,
    pub cloud_api_key_set: bool,
}

impl ConfigSummary {
    pub fn has_project(&self, name: &str) -> bool {
        self.projects.contains_key(name)
    }
}

#[derive(Debug)]
pub enum ConfigError {
    Missing,
    TooLarge,
    Unreadable(io::Error),
    Invalid,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Missing => "config.json is missing",
            Self::TooLarge => "config.json is larger than the reader's bound",
            Self::Unreadable(_) => "config.json cannot be read",
            Self::Invalid => "config.json is not a JSON object the reader understands",
        })
    }
}

impl std::error::Error for ConfigError {}

/// The config folder by Basic Memory's own order: `BASIC_MEMORY_CONFIG_DIR`, else
/// `$XDG_CONFIG_HOME/basic-memory`, else `~/.basic-memory` [bm-src `config_models.py`
/// `resolve_data_dir`].
pub fn config_dir(env: &EnvMap, home: &Path) -> PathBuf {
    let set = |name: &str| {
        env.get(std::ffi::OsStr::new(name))
            .filter(|value| !value.is_empty())
    };
    if let Some(dir) = set("BASIC_MEMORY_CONFIG_DIR") {
        PathBuf::from(dir)
    } else if let Some(xdg) = set("XDG_CONFIG_HOME") {
        PathBuf::from(xdg).join("basic-memory")
    } else {
        home.join(".basic-memory")
    }
}

/// Read `<folder>/config.json`.
pub fn read_summary(folder: &Path) -> Result<ConfigSummary, ConfigError> {
    let file = match File::open(folder.join("config.json")) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(ConfigError::Missing),
        Err(error) => return Err(ConfigError::Unreadable(error)),
    };
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(ConfigError::Unreadable)?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(ConfigError::TooLarge);
    }
    parse_summary(&bytes)
}

pub fn parse_summary(bytes: &[u8]) -> Result<ConfigSummary, ConfigError> {
    // A derived struct also reads a JSON array; a config is an object.
    if bytes.iter().find(|byte| !byte.is_ascii_whitespace()) != Some(&b'{') {
        return Err(ConfigError::Invalid);
    }
    let raw: Raw = serde_json::from_slice(bytes).map_err(|_| ConfigError::Invalid)?;
    Ok(ConfigSummary {
        projects: raw
            .projects
            .as_ref()
            .map(|projects| projects.0.clone())
            .unwrap_or_default(),
        project_paths: raw.projects.map(|projects| projects.1).unwrap_or_default(),
        auto_update: raw.auto_update.and_then(|value| value.0),
        database_backend: raw.database_backend.and_then(|value| value.0),
        project_root: raw.project_root.and_then(|value| value.0),
        cloud_api_key_set: raw.cloud_api_key.is_some_and(|key| key.0),
    })
}

#[derive(Deserialize)]
struct Raw {
    #[serde(default)]
    projects: Option<Projects>,
    #[serde(default)]
    auto_update: Option<Flag>,
    #[serde(default)]
    database_backend: Option<Text>,
    #[serde(default)]
    project_root: Option<Text>,
    #[serde(default)]
    cloud_api_key: Option<KeySet>,
}

/// A boolean, or nothing for any other value.
struct Flag(Option<bool>);

impl<'de> Deserialize<'de> for Flag {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Flag;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a boolean")
            }
            fn visit_bool<E>(self, value: bool) -> Result<Flag, E> {
                Ok(Flag(Some(value)))
            }
            fn visit_unit<E>(self) -> Result<Flag, E> {
                Ok(Flag(None))
            }
            fn visit_str<E>(self, _: &str) -> Result<Flag, E> {
                Ok(Flag(None))
            }
            fn visit_i64<E>(self, _: i64) -> Result<Flag, E> {
                Ok(Flag(None))
            }
            fn visit_u64<E>(self, _: u64) -> Result<Flag, E> {
                Ok(Flag(None))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Flag, E> {
                Ok(Flag(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Flag, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(Flag(None))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Flag, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(Flag(None))
            }
        }
        deserializer.deserialize_any(V)
    }
}

/// A string, or nothing for any other value.
struct Text(Option<String>);

impl<'de> Deserialize<'de> for Text {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Any {
            Text(String),
            Other(IgnoredAny),
        }
        Ok(Self(match Any::deserialize(deserializer)? {
            Any::Text(text) if !text.is_empty() => Some(text),
            _ => None,
        }))
    }
}

/// Whether a key holds a non-empty string. The string itself is dropped at once.
struct KeySet(bool);

impl<'de> Deserialize<'de> for KeySet {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self(Text::deserialize(deserializer)?.0.is_some()))
    }
}

struct Projects(BTreeMap<String, ProjectMode>, BTreeMap<String, String>);

impl<'de> Deserialize<'de> for Projects {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Projects;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a map of projects")
            }
            fn visit_unit<E>(self) -> Result<Projects, E> {
                Ok(Projects(BTreeMap::new(), BTreeMap::new()))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Projects, A::Error> {
                let (mut projects, mut paths) = (BTreeMap::new(), BTreeMap::new());
                while let Some(name) = map.next_key::<String>()? {
                    let entry = map.next_value::<Entry>()?;
                    if let Some(path) = entry.1
                        && (name.starts_with("ade-") || name == "memory")
                    {
                        paths.insert(name.clone(), path);
                    }
                    projects.insert(name, entry.0);
                }
                Ok(Projects(projects, paths))
            }
        }
        deserializer.deserialize_any(V)
    }
}

/// One project entry: the older form is a bare path string (local), the current one an object.
struct Entry(ProjectMode, Option<String>);

impl<'de> Deserialize<'de> for Entry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Entry;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a project entry")
            }
            fn visit_str<E>(self, path: &str) -> Result<Entry, E> {
                Ok(Entry(ProjectMode::Local, Some(path.to_owned())))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Entry, A::Error> {
                let mut mode = ProjectMode::Local;
                let mut path = None;
                while let Some(key) = map.next_key::<String>()? {
                    if key == "path" {
                        path = map.next_value::<Text>()?.0;
                    } else if key == "mode" {
                        mode = match map.next_value::<Text>()?.0.as_deref() {
                            Some("local") => ProjectMode::Local,
                            Some("cloud") => ProjectMode::Cloud,
                            _ => ProjectMode::Other,
                        };
                    } else {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
                Ok(Entry(mode, path))
            }
        }
        deserializer.deserialize_any(V)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_paths_of_ades_own_projects_are_kept() {
        let summary = parse_summary(
            br#"{"projects": {"main": {"path": "/private/notes", "mode": "local"},
                "ade-shop": {"path": "/n/shop", "mode": "local"},
                "memory": "/n/memory"}}"#,
        )
        .unwrap();
        assert_eq!(summary.project_paths.len(), 2);
        assert_eq!(summary.project_paths["ade-shop"], "/n/shop");
        assert_eq!(summary.project_paths["memory"], "/n/memory");
        assert!(!summary.project_paths.contains_key("main"));
    }

    #[test]
    fn keeps_only_the_listed_keys_and_never_the_key_value() {
        let summary = parse_summary(
            br#"{"projects": {"a": {"path": "/n/a", "mode": "local", "workspace_id": "w"},
                "b": {"path": "/n/b", "mode": "cloud"}, "old": "/n/old"},
              "auto_update": false, "database_backend": "sqlite", "project_root": "/r",
              "cloud_api_key": "bm_secret_value", "log_level": "INFO", "extra": [1, {"x": 2}]}"#,
        )
        .unwrap();
        assert_eq!(summary.projects["a"], ProjectMode::Local);
        assert_eq!(summary.projects["b"], ProjectMode::Cloud);
        assert_eq!(summary.projects["old"], ProjectMode::Local);
        assert_eq!(summary.auto_update, Some(false));
        assert_eq!(summary.database_backend.as_deref(), Some("sqlite"));
        assert_eq!(summary.project_root.as_deref(), Some("/r"));
        assert!(summary.cloud_api_key_set);
        assert!(!format!("{summary:?}").contains("bm_secret_value"));
    }

    #[test]
    fn absent_and_odd_values_are_unset() {
        let summary = parse_summary(
            br#"{"auto_update": "no", "project_root": null, "cloud_api_key": "", "projects": null}"#,
        )
        .unwrap();
        assert_eq!(summary, ConfigSummary::default());
        assert!(parse_summary(b"[]").is_err());
        assert!(parse_summary(b"{").is_err());
    }

    #[test]
    fn config_folder_order() {
        let base = std::env::temp_dir();
        let home = base.join("u");
        let mut env = EnvMap::new();
        assert_eq!(config_dir(&env, &home), home.join(".basic-memory"));
        env.insert("XDG_CONFIG_HOME".into(), base.join("x").into());
        assert_eq!(config_dir(&env, &home), base.join("x").join("basic-memory"));
        env.insert("BASIC_MEMORY_CONFIG_DIR".into(), base.join("c").into());
        assert_eq!(config_dir(&env, &home), base.join("c"));
    }
}
