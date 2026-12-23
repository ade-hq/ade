//! The two detection rows of 1.3 that the layer needs, «Rulesync local file» and «Rulesync
//! version», and the line of 1.5 with its five conditions.
//!
//! Only the listed keys of a configuration file are kept (`targets`, `features`, `global`,
//! `inputRoot`, `inputRoots`, and for other base files the names of Rulesync's own keys); the
//! values of every other key are dropped when the file is parsed. Every file is read through the
//! credential guard under its own folder. Nothing is run, and nothing is written here.

use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fmt,
    path::{Component, Path, PathBuf},
};

use ade_platform::{Environment, Shells};
use serde_json::{Value, json};

use crate::homes::{
    Client, Feature, ProjectionError, Reason,
    fs::{EntryKind, HomeFs},
    guard::Guard,
    hashing::sha256_hex,
    jsonc,
};

/// The file ADE creates beside his `rulesync.jsonc`.
pub const LOCAL_FILE: &str = "rulesync.local.jsonc";
/// The oldest Rulesync whose resolver was read for the contract (1.5 condition 5).
pub const MINIMUM_VERSION: Version = Version {
    major: 43,
    minor: 18,
    patch: 1,
};

const CONFIG_LIMIT: u64 = 1024 * 1024;
const MANIFEST_LIMIT: u64 = 1024 * 1024;
const ANCESTORS: usize = 6;
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    /// `43.20.0` or `v43.20.0`. A pre-release or any other shape is not a version ADE reads.
    pub fn parse(text: &str) -> Option<Version> {
        let mut parts = text
            .trim()
            .strip_prefix('v')
            .unwrap_or(text.trim())
            .split('.');
        let mut number = || {
            let part = parts.next()?;
            (!part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
                .then(|| part.parse::<u64>().ok())
                .flatten()
        };
        let version = Version {
            major: number()?,
            minor: number()?,
            patch: number()?,
        };
        parts.next().is_none().then_some(version)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "v{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// The «Rulesync version» row: a version, or `unknown` for an install that has no package
/// metadata (a single-binary install).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RulesyncVersion {
    Known(Version),
    Unknown,
}

/// The program `rulesync` that a shell would run for `path`: the first executable file of that
/// name, found by the platform's own search, then read by realpath: the `version` key of its npm
/// package's `package.json`, or the version folder of a Homebrew install. Nothing is run.
pub fn rulesync_version(fs: &dyn HomeFs, shells: &dyn Shells, path: &OsStr) -> RulesyncVersion {
    let mut env = Environment::new();
    env.set("PATH", path);
    let Some(real) = shells
        .resolve_program(OsStr::new("rulesync"), &env)
        .ok()
        .and_then(|program| fs.canonicalize(&program).ok())
    else {
        return RulesyncVersion::Unknown;
    };
    package_version(fs, &real)
        .or_else(|| homebrew_version(&real))
        .map_or(RulesyncVersion::Unknown, RulesyncVersion::Known)
}

fn package_version(fs: &dyn HomeFs, real: &Path) -> Option<Version> {
    let mut dir = real.parent()?;
    for _ in 0..ANCESTORS {
        let manifest = dir.join("package.json");
        if fs
            .metadata(&manifest)
            .is_ok_and(|meta| meta.kind == EntryKind::File)
            && let Ok(resolved) = Guard::new(fs, dir).admit(&manifest)
            && let Ok(bytes) = fs.read(&resolved, MANIFEST_LIMIT)
            && let Ok(Value::Object(package)) = serde_json::from_slice::<Value>(&bytes)
            && package.get("name").and_then(Value::as_str) == Some("rulesync")
        {
            return package
                .get("version")
                .and_then(Value::as_str)
                .and_then(Version::parse);
        }
        dir = dir.parent()?;
    }
    None
}

/// `.../Cellar/rulesync/<version>/...`.
fn homebrew_version(real: &Path) -> Option<Version> {
    let names: Vec<&str> = real
        .components()
        .filter_map(|component| match component {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect();
    names
        .windows(3)
        .find(|window| window[0] == "Cellar" && window[1] == "rulesync")
        .and_then(|window| Version::parse(window[2]))
}

/// The keys of one Rulesync configuration file that the layer reads.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConfigKeys {
    /// The targets named: a list, or the keys of the object form.
    pub targets: Option<Vec<String>>,
    /// The object form of `targets`: a target and the features it takes.
    pub target_features: BTreeMap<String, Vec<String>>,
    pub features: Option<Vec<String>>,
    /// The object form of `features`: a target and its features.
    pub features_by_target: BTreeMap<String, Vec<String>>,
    /// The file has an `outputRoots` key: a run may write into a project (1.3).
    pub has_output_roots: bool,
    /// Whether the file has a `global` key at all, whatever its value (1.5 condition 4).
    pub has_global: bool,
    pub global: Option<bool>,
    pub input_root: Option<String>,
    pub input_roots: Option<Vec<String>>,
    /// A root key of the wrong type.
    pub roots_invalid: bool,
}

/// A list of names: a text, a list of texts, the keys set `true` in an object like
/// `{"skills": true, "rules": false}`, or `true` for everything. An empty result is a choice of
/// nothing, not of everything.
fn names(value: &Value) -> Vec<String> {
    match value {
        Value::String(text) => vec![text.clone()],
        Value::Array(items) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect(),
        Value::Object(map) => map
            .iter()
            .filter(|(_, enabled)| enabled.as_bool() == Some(true))
            .map(|(key, _)| key.clone())
            .collect(),
        Value::Bool(true) => vec!["*".to_owned()],
        _ => Vec::new(),
    }
}

/// The object form of `targets` or `features`: each target with its list, an empty one kept.
fn by_target(map: &serde_json::Map<String, Value>) -> BTreeMap<String, Vec<String>> {
    map.iter()
        .map(|(target, value)| (target.clone(), names(value)))
        .collect()
}

fn read_keys(fs: &dyn HomeFs, dir: &Path, path: &Path) -> Result<ConfigKeys, ProjectionError> {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let resolved = Guard::new(fs, dir)
        .admit(path)
        .map_err(|_| ProjectionError::new(Reason::Guard, name.clone()))?;
    let bytes = fs
        .read(&resolved, CONFIG_LIMIT)
        .map_err(|_| ProjectionError::new(Reason::Io, name.clone()))?;
    let Some(Value::Object(map)) = jsonc::parse(&bytes) else {
        return Err(ProjectionError::new(Reason::Source, name));
    };
    let mut roots_invalid = false;
    let input_root = match map.get("inputRoot") {
        None => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => {
            roots_invalid = true;
            None
        }
    };
    let input_roots = match map.get("inputRoots") {
        None => None,
        Some(Value::Array(items)) => {
            let roots: Vec<String> = items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect();
            roots_invalid |= roots.len() != items.len();
            Some(roots)
        }
        Some(_) => {
            roots_invalid = true;
            None
        }
    };
    Ok(ConfigKeys {
        targets: match map.get("targets") {
            None => None,
            Some(Value::Object(targets)) => Some(targets.keys().cloned().collect()),
            Some(other) => Some(names(other)),
        },
        target_features: match map.get("targets") {
            Some(Value::Object(targets)) => by_target(targets),
            _ => BTreeMap::new(),
        },
        features: match map.get("features") {
            None | Some(Value::Object(_)) => None,
            Some(other) => Some(names(other)),
        },
        features_by_target: match map.get("features") {
            Some(Value::Object(features)) => by_target(features),
            _ => BTreeMap::new(),
        },
        has_output_roots: map.contains_key("outputRoots"),
        has_global: map.contains_key("global"),
        global: map.get("global").and_then(Value::as_bool),
        input_root,
        input_roots,
        roots_invalid,
    })
}

/// The «Rulesync local file» row: whether it exists, and its keys when it can be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalFile {
    pub keys: Option<ConfigKeys>,
}

/// His Rulesync source as the layer reads it: the base file, the local file beside it, and any
/// other file there that could be a base file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerSource {
    /// The folder of his `rulesync.jsonc`, which the line assumes his runs start in.
    pub dir: PathBuf,
    pub base_file: PathBuf,
    pub base: ConfigKeys,
    pub local_file: PathBuf,
    pub local: Option<LocalFile>,
    /// Names of other `.json` and `.jsonc` files of the folder that hold a Rulesync key.
    pub other_base_files: Vec<String>,
}

/// His input roots, as his files give them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HisRoots {
    /// In his order, absolute; a relative entry is resolved against `dir`, the working folder the
    /// line assumes.
    pub roots: Vec<PathBuf>,
    /// A file sets `inputRoots` or `inputRoot`.
    pub keyed: bool,
    /// Entries that are not absolute, as written.
    pub relative: Vec<String>,
    pub invalid: bool,
}

/// Removes `.` and `..` lexically.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

impl LayerSource {
    /// Reads the source in `dir`. Fails when there is no base file, or one that cannot be read.
    pub fn read(fs: &dyn HomeFs, dir: &Path) -> Result<LayerSource, ProjectionError> {
        let is_file = |path: &Path| {
            fs.metadata(path)
                .is_ok_and(|meta| meta.kind == EntryKind::File)
        };
        let base_file = ["rulesync.jsonc", "rulesync.json"]
            .into_iter()
            .map(|name| dir.join(name))
            .find(|path| is_file(path))
            .ok_or_else(|| ProjectionError::new(Reason::Source, "rulesync.jsonc"))?;
        let base = read_keys(fs, dir, &base_file)?;
        let local_file = dir.join(LOCAL_FILE);
        let local = fs.metadata(&local_file).ok().map(|_| LocalFile {
            keys: read_keys(fs, dir, &local_file).ok(),
        });
        let base_name = base_file.file_name().map(|name| name.to_owned());
        let mut other_base_files = Vec::new();
        for entry in fs
            .read_dir(dir)
            .map_err(|_| ProjectionError::new(Reason::Io, "the Rulesync folder"))?
        {
            let name = entry.text();
            // Any other `.jsonc` file of the folder, and any `rulesync*.json`, could be a base file
            // a wrapper passes with `--config`, and one ADE cannot read cannot be ruled out:
            // either way the line is only shown (1.5 condition 3). Nothing is read.
            let candidate = name.ends_with(".jsonc")
                || (name.starts_with("rulesync") && name.ends_with(".json"));
            if !matches!(entry.kind, EntryKind::File | EntryKind::Link)
                || !candidate
                || Some(&entry.name) == base_name.as_ref()
                || name == LOCAL_FILE
            {
                continue;
            }
            other_base_files.push(name);
        }
        Ok(LayerSource {
            dir: dir.to_owned(),
            base_file,
            base,
            local_file,
            local,
            other_base_files,
        })
    }

    /// Keys of the local file when it exists and could be read.
    fn local_keys(&self) -> Option<&ConfigKeys> {
        self.local.as_ref().and_then(|local| local.keys.as_ref())
    }

    /// The local file's keys override the base file's, key by key (1.5).
    fn effective<T>(&self, pick: impl Fn(&ConfigKeys) -> Option<T>) -> Option<T> {
        self.local_keys()
            .and_then(&pick)
            .or_else(|| pick(&self.base))
    }

    /// The clients his run generates for.
    pub fn targets(&self) -> Vec<Client> {
        let names = self
            .effective(|keys| keys.targets.clone())
            .unwrap_or_default();
        if names.iter().any(|name| name == "*") {
            return Client::REGISTERED.to_vec();
        }
        Client::REGISTERED
            .into_iter()
            .filter(|client| names.iter().any(|name| name == client.rulesync_target()))
            .collect()
    }

    /// The features his run generates for `client`: the target's own list in the object form of
    /// `targets` or `features`, else the plain list; none listed, or `*`, is all of them.
    pub fn features_for(&self, client: Client) -> Vec<Feature> {
        let name = client.rulesync_target();
        let names = self
            .effective(|keys| {
                keys.target_features
                    .get(name)
                    .or_else(|| keys.target_features.get("*"))
                    .or_else(|| keys.features_by_target.get(name))
                    .or_else(|| keys.features_by_target.get("*"))
                    .or(keys.features.as_ref())
                    .cloned()
            })
            // Nothing chosen anywhere is all features; an explicit empty choice is none.
            .unwrap_or_else(|| vec!["*".to_owned()]);
        if names.iter().any(|name| name == "*") {
            return Feature::ALL.to_vec();
        }
        names
            .iter()
            .filter_map(|name| Feature::parse(name))
            .collect()
    }

    /// Whether his run may write into a project and not into the plain homes: his file says
    /// `global: false`, or has `outputRoots` and no `global` key (a command line `--global` could
    /// still turn global mode on, which ADE cannot see).
    pub fn project_scope(&self) -> bool {
        match self.global() {
            Some(global) => !global,
            None => {
                self.base.has_output_roots
                    || self.local_keys().is_some_and(|keys| keys.has_output_roots)
            }
        }
    }

    /// His roots without the layer: what the check reads as his own tree. The layer is among
    /// `his_roots` once ADE wrote the local file.
    pub fn owner_roots(&self, layer: &Path) -> Vec<PathBuf> {
        let mut roots = self.his_roots().roots;
        roots.retain(|root| root != layer);
        roots
    }

    /// The `global` value of the effective configuration, if either file sets one.
    pub fn global(&self) -> Option<bool> {
        self.effective(|keys| keys.global)
    }

    /// His roots, in his order (1.5): his `inputRoots` when a file sets them, else his `inputRoot`
    /// expanded to `<inputRoot>/.rulesync`, else `<working folder>/.rulesync`.
    pub fn his_roots(&self) -> HisRoots {
        let invalid =
            self.base.roots_invalid || self.local_keys().is_some_and(|keys| keys.roots_invalid);
        let list = self
            .effective(|keys| keys.input_roots.clone())
            .filter(|list| !list.is_empty());
        let single = self.effective(|keys| keys.input_root.clone());
        let (entries, expand) = match (list, single) {
            (Some(list), _) => (list, false),
            (None, Some(root)) => (vec![root], true),
            (None, None) => {
                return HisRoots {
                    roots: vec![self.dir.join(".rulesync")],
                    keyed: false,
                    relative: Vec::new(),
                    invalid,
                };
            }
        };
        let mut relative = Vec::new();
        let roots = entries
            .iter()
            .map(|entry| {
                let path = Path::new(entry);
                let resolved = if path.is_absolute() {
                    lexical(path)
                } else {
                    relative.push(entry.clone());
                    lexical(&self.dir.join(path))
                };
                if expand {
                    resolved.join(".rulesync")
                } else {
                    resolved
                }
            })
            .collect();
        HisRoots {
            roots,
            keyed: true,
            relative,
            invalid,
        }
    }
}

/// Which file a `global` key was found in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigFile {
    Base,
    Local,
}

/// Why the line is shown and not written (1.5, "When ADE writes the file").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocker {
    /// Condition 3: no file sets `inputRoots` or `inputRoot`, so his runs read the `.rulesync` of
    /// whatever folder they start in.
    NoRootKey,
    /// Condition 3: a root key of the wrong type, or a path that is not text.
    InvalidRoots,
    /// Condition 3: an entry that is not absolute, as written.
    RelativeEntry(String),
    /// Condition 3: another file of the folder that could be the base file a run passes.
    SecondBaseFile(String),
    /// Condition 2: a `rulesync.local.jsonc` exists. ADE never opens it for writing.
    ExistingLocalFile,
    /// Condition 4: with an input root in a file, Rulesync ignores that file's `global: true`.
    GlobalKey(ConfigFile),
    /// Condition 5.
    VersionBelowMinimum(Version),
    VersionUnknown,
    /// His roots already name the layer folder.
    LayerNamed,
}

/// The line, the file it belongs in and what it assumes (1.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerLine {
    /// "right only if your Rulesync runs use <this file> and start in <the working folder>".
    pub base_file: PathBuf,
    pub working_folder: PathBuf,
    pub local_file: PathBuf,
    /// The layer first, then his roots in his order.
    pub roots: Vec<PathBuf>,
    /// The exact content of the file ADE would create.
    pub content: String,
    pub content_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayerPlan {
    pub line: LayerLine,
    pub blockers: Vec<Blocker>,
}

impl LayerPlan {
    /// All five conditions hold, so ADE may create the file once the owner chose the layer.
    pub fn writable(&self) -> bool {
        self.blockers.is_empty()
    }
}

/// The line for his source, and the conditions that stop ADE from writing it. `layer` is the
/// layer folder, absolute.
pub fn plan(source: &LayerSource, version: RulesyncVersion, layer: &Path) -> LayerPlan {
    let mut his = source.his_roots();
    // The layer among his roots is ADE's own line once the local file exists: the line is stable
    // after it was written. Named in his base file, it is a reason not to write it again.
    let named = his.roots.iter().any(|root| root == layer);
    his.roots.retain(|root| root != layer);
    let mut blockers = Vec::new();
    if his.invalid {
        blockers.push(Blocker::InvalidRoots);
    } else if !his.keyed {
        blockers.push(Blocker::NoRootKey);
    }
    blockers.extend(his.relative.iter().cloned().map(Blocker::RelativeEntry));
    blockers.extend(
        source
            .other_base_files
            .iter()
            .cloned()
            .map(Blocker::SecondBaseFile),
    );
    if source.local.is_some() {
        blockers.push(Blocker::ExistingLocalFile);
    }
    if source.base.has_global {
        blockers.push(Blocker::GlobalKey(ConfigFile::Base));
    }
    if source.local_keys().is_some_and(|keys| keys.has_global) {
        blockers.push(Blocker::GlobalKey(ConfigFile::Local));
    }
    match version {
        RulesyncVersion::Known(known) if known < MINIMUM_VERSION => {
            blockers.push(Blocker::VersionBelowMinimum(known));
        }
        RulesyncVersion::Known(_) => {}
        RulesyncVersion::Unknown => blockers.push(Blocker::VersionUnknown),
    }
    if named && source.local.is_none() {
        blockers.push(Blocker::LayerNamed);
    }
    let mut roots = vec![layer.to_owned()];
    roots.extend(his.roots);
    let texts: Option<Vec<&str>> = roots.iter().map(|root| root.to_str()).collect();
    let texts = texts.unwrap_or_else(|| {
        blockers.push(Blocker::InvalidRoots);
        Vec::new()
    });
    let content = format!(
        "{}\n",
        serde_json::to_string_pretty(&json!({ "inputRoots": texts }))
            .expect("a list of strings serializes")
    );
    LayerPlan {
        line: LayerLine {
            base_file: source.base_file.clone(),
            working_folder: source.dir.clone(),
            local_file: source.local_file.clone(),
            roots,
            content_hash: sha256_hex(content.as_bytes()),
            content,
        },
        blockers,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_parse_in_the_shapes_package_metadata_has() {
        assert_eq!(
            Version::parse("43.20.0"),
            Some(Version {
                major: 43,
                minor: 20,
                patch: 0
            })
        );
        assert_eq!(Version::parse("v46.0.0"), Version::parse("46.0.0"));
        for other in ["", "43.20", "43.20.0.1", "43.20.0-beta.1", "a.b.c", "43..1"] {
            assert_eq!(Version::parse(other), None, "{other}");
        }
        assert!(Version::parse("43.18.0").unwrap() < MINIMUM_VERSION);
        assert!(Version::parse("43.18.1").unwrap() >= MINIMUM_VERSION);
        assert!(Version::parse("44.0.0").unwrap() > MINIMUM_VERSION);
    }

    #[test]
    fn a_homebrew_folder_names_the_version() {
        assert_eq!(
            homebrew_version(Path::new(
                "/opt/homebrew/Cellar/rulesync/43.20.0/bin/rulesync"
            )),
            Version::parse("43.20.0")
        );
        assert_eq!(homebrew_version(Path::new("/usr/bin/rulesync")), None);
    }

    fn keys(roots: Option<&[&str]>, root: Option<&str>) -> ConfigKeys {
        ConfigKeys {
            input_roots: roots.map(|roots| roots.iter().map(|root| (*root).to_owned()).collect()),
            input_root: root.map(str::to_owned),
            ..ConfigKeys::default()
        }
    }

    fn source(base: ConfigKeys) -> LayerSource {
        LayerSource {
            dir: PathBuf::from("/srv/o/.config/rulesync"),
            base_file: PathBuf::from("/srv/o/.config/rulesync/rulesync.jsonc"),
            base,
            local_file: PathBuf::from("/srv/o/.config/rulesync/rulesync.local.jsonc"),
            local: None,
            other_base_files: Vec::new(),
        }
    }

    const LAYER: &str = "/data/rulesync-layer";
    const KNOWN: RulesyncVersion = RulesyncVersion::Known(Version {
        major: 43,
        minor: 20,
        patch: 0,
    });

    /// A Unix absolute path as an absolute path of this platform. On Windows a root without a
    /// drive takes the drive of the run's working folder, so his line would depend on where his
    /// runs start (homes.md 1.5); a real Windows root names its drive.
    fn absolute(unix: &str) -> String {
        if ade_platform::host_os() == ade_platform::HostOs::Windows {
            format!("C:{}", unix.replace('/', "\\"))
        } else {
            unix.to_owned()
        }
    }

    #[test]
    fn the_line_is_the_layer_then_his_roots_in_his_order() {
        let (first, second) = (absolute("/a/.rulesync"), absolute("/b/.rulesync"));
        let plan = plan(
            &source(keys(Some(&[first.as_str(), second.as_str()]), None)),
            KNOWN,
            Path::new(LAYER),
        );
        assert!(plan.writable(), "{:?}", plan.blockers);
        let parsed: Value = serde_json::from_str(&plan.line.content).unwrap();
        assert_eq!(parsed, json!({"inputRoots": [LAYER, first, second]}));
        assert_eq!(
            plan.line.content_hash,
            sha256_hex(plan.line.content.as_bytes())
        );

        let root = absolute("/c");
        let single = super::plan(
            &source(keys(None, Some(root.as_str()))),
            KNOWN,
            Path::new(LAYER),
        );
        assert!(single.writable());
        assert_eq!(
            single.line.roots,
            [
                PathBuf::from(LAYER),
                PathBuf::from(absolute("/c/.rulesync"))
            ]
        );
    }

    #[test]
    fn each_condition_that_fails_is_named_and_the_line_is_still_shown() {
        let layer_text = absolute(LAYER);
        let layer = Path::new(&layer_text);
        let root = absolute("/a");
        let blockers = |source: &LayerSource, version| plan(source, version, layer).blockers;

        // No root key: his runs read the `.rulesync` of the folder they start in.
        let none = source(ConfigKeys::default());
        assert_eq!(blockers(&none, KNOWN), [Blocker::NoRootKey]);
        let shown = plan(&none, KNOWN, layer);
        assert_eq!(
            shown.line.roots,
            [
                layer.to_path_buf(),
                PathBuf::from("/srv/o/.config/rulesync/.rulesync")
            ]
        );
        assert_eq!(shown.line.working_folder, none.dir);
        assert_eq!(shown.line.base_file, none.base_file);

        // A relative entry, resolved against the folder the line assumes.
        let rulesync = absolute("/a/.rulesync");
        let relative = source(keys(Some(&[rulesync.as_str(), "mine/.rulesync"]), None));
        assert_eq!(
            blockers(&relative, KNOWN),
            [Blocker::RelativeEntry("mine/.rulesync".into())]
        );
        assert_eq!(
            plan(&relative, KNOWN, layer).line.roots[2],
            PathBuf::from("/srv/o/.config/rulesync/mine/.rulesync")
        );
        assert_eq!(
            blockers(&source(keys(None, Some("~/rs"))), KNOWN),
            [Blocker::RelativeEntry("~/rs".into())]
        );

        let mut second = source(keys(Some(&[root.as_str()]), None));
        second.other_base_files = vec!["wrapper.jsonc".into()];
        assert_eq!(
            blockers(&second, KNOWN),
            [Blocker::SecondBaseFile("wrapper.jsonc".into())]
        );

        let mut local = source(keys(Some(&[root.as_str()]), None));
        local.local = Some(LocalFile { keys: None });
        assert_eq!(blockers(&local, KNOWN), [Blocker::ExistingLocalFile]);

        let mut global = source(ConfigKeys {
            has_global: true,
            global: Some(true),
            ..keys(Some(&[root.as_str()]), None)
        });
        assert_eq!(
            blockers(&global, KNOWN),
            [Blocker::GlobalKey(ConfigFile::Base)]
        );
        global.base.has_global = false;
        global.local = Some(LocalFile {
            keys: Some(ConfigKeys {
                has_global: true,
                ..ConfigKeys::default()
            }),
        });
        assert!(blockers(&global, KNOWN).contains(&Blocker::GlobalKey(ConfigFile::Local)));

        let fine = source(keys(Some(&[root.as_str()]), None));
        let old = RulesyncVersion::Known(Version::parse("43.18.0").unwrap());
        assert_eq!(
            blockers(&fine, old),
            [Blocker::VersionBelowMinimum(
                Version::parse("43.18.0").unwrap()
            )]
        );
        assert_eq!(
            blockers(&fine, RulesyncVersion::Unknown),
            [Blocker::VersionUnknown]
        );
        assert!(blockers(&fine, RulesyncVersion::Known(MINIMUM_VERSION)).is_empty());

        let named = source(keys(Some(&[layer_text.as_str()]), None));
        assert_eq!(blockers(&named, KNOWN), [Blocker::LayerNamed]);
        let mut wrong = source(keys(Some(&[root.as_str()]), None));
        wrong.base.roots_invalid = true;
        assert_eq!(blockers(&wrong, KNOWN), [Blocker::InvalidRoots]);
    }

    #[test]
    fn the_local_file_overrides_the_base_file_key_by_key() {
        let mut layered = source(ConfigKeys {
            targets: Some(vec!["claudecode".into()]),
            ..keys(Some(&["/base"]), None)
        });
        layered.local = Some(LocalFile {
            keys: Some(ConfigKeys {
                targets: Some(vec!["*".into()]),
                ..keys(None, Some("/local"))
            }),
        });
        assert_eq!(layered.targets(), Client::REGISTERED.to_vec());
        // `inputRoots` still comes from the base; it wins over `inputRoot`.
        assert_eq!(layered.his_roots().roots, [PathBuf::from("/base")]);
        assert_eq!(layered.features_for(Client::Codex), Feature::ALL.to_vec());
    }

    #[test]
    fn features_follow_the_target_in_either_object_form() {
        let mut by_targets = source(ConfigKeys::default());
        by_targets.base.targets = Some(vec!["claudecode".into(), "codexcli".into()]);
        by_targets.base.target_features = BTreeMap::from([
            ("claudecode".to_owned(), vec!["skills".to_owned()]),
            ("codexcli".to_owned(), vec!["rules".to_owned()]),
        ]);
        assert_eq!(
            by_targets.targets(),
            [Client::ClaudeCode, Client::Codex].to_vec()
        );
        assert_eq!(
            by_targets.features_for(Client::ClaudeCode),
            [Feature::Skills]
        );
        assert_eq!(by_targets.features_for(Client::Codex), [Feature::Rules]);

        let mut by_features = source(ConfigKeys::default());
        by_features.base.features = Some(vec!["mcp".into()]);
        by_features.base.features_by_target = BTreeMap::from([(
            "qwencode".to_owned(),
            vec!["rules".to_owned(), "skills".to_owned()],
        )]);
        assert_eq!(
            by_features.features_for(Client::QwenCode),
            [Feature::Rules, Feature::Skills]
        );
        assert_eq!(by_features.features_for(Client::Codex), [Feature::Mcp]);
    }

    #[test]
    fn output_roots_without_a_global_key_may_be_a_project_run() {
        let mut project = source(ConfigKeys::default());
        assert!(!project.project_scope());
        project.base.has_output_roots = true;
        assert!(project.project_scope());
        project.base.global = Some(true);
        project.base.has_global = true;
        assert!(!project.project_scope());
        project.base.global = Some(false);
        assert!(project.project_scope());
    }

    #[test]
    fn the_owner_roots_leave_the_layer_out_wherever_it_stands() {
        let mut after = source(keys(Some(&["/a/.rulesync"]), None));
        after.local = Some(LocalFile {
            keys: Some(keys(Some(&[LAYER, "/a/.rulesync", "/b/.rulesync"]), None)),
        });
        assert_eq!(
            after.owner_roots(Path::new(LAYER)),
            [PathBuf::from("/a/.rulesync"), PathBuf::from("/b/.rulesync")]
        );
    }

    #[test]
    fn a_feature_map_enables_its_true_keys_and_an_empty_choice_is_none() {
        let mut map = source(ConfigKeys::default());
        map.base.targets = Some(vec![
            "claudecode".into(),
            "codexcli".into(),
            "qwencode".into(),
        ]);
        map.base.target_features = BTreeMap::from([
            (
                "claudecode".to_owned(),
                names(&json!({"skills": true, "rules": false})),
            ),
            ("codexcli".to_owned(), names(&json!([]))),
            ("qwencode".to_owned(), names(&json!({}))),
        ]);
        assert_eq!(map.features_for(Client::ClaudeCode), [Feature::Skills]);
        assert_eq!(map.features_for(Client::Codex), []);
        assert_eq!(map.features_for(Client::QwenCode), []);
        // A target the map does not name, with no plain list, takes all of them.
        assert_eq!(map.features_for(Client::Antigravity), Feature::ALL.to_vec());

        let mut plain = source(ConfigKeys::default());
        plain.base.features = Some(Vec::new());
        assert_eq!(plain.features_for(Client::Codex), []);
        plain.base.features = Some(names(&json!({"rules": true, "mcp": false})));
        assert_eq!(plain.features_for(Client::Codex), [Feature::Rules]);
    }
}
