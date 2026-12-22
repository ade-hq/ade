//! A person's own skills and rules in the homes ADE creates (1.6, "A person's own copy").
//!
//! The person names a folder once and confirms what ADE read there. ADE only reads the folder: it
//! takes its rules and skills into a copy of its own, `<data>/owner-source/<hash>/`, and the
//! generations of the created homes read that copy, never the live folder. So a change of the
//! folder reaches no account before it is confirmed, and the version before can be written again
//! after the folder has changed or gone.
//!
//! Hooks and MCP servers are never taken, and neither is anything whose name the credential guard
//! refuses. What Rulesync could not read is left out by name, since one such item would fail the
//! whole run.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use ade_platform::Paths;
use serde_json::{Map, Value, json};

use super::{
    Client, Feature, HomeFs, ProjectionError, Reason, StdFs,
    fs::EntryKind,
    guard::refused_name,
    hashing::{FileDigest, dir_hash, hashed_mode, sha256_hex},
    layer::config::LayerSource,
    manifest::ManifestStore,
    plan::is_plain_relative,
    project::{OwnerRoot, account_component},
    projector::{Pending, StateStore},
    snapshot::{self, Copied},
    source::{RefusedItem, RefusedWhy, parse_front_matter},
};

/// The clients whose created homes get the copy.
pub const CLIENTS: [Client; 2] = [Client::ClaudeCode, Client::Codex];

/// What a generation from the copy writes: never hooks and never MCP servers.
pub const FEATURES: [Feature; 2] = [Feature::Rules, Feature::Skills];

const FOLDER: &str = "owner-source";
const STATE: &str = "state.json";
const FORMAT: u64 = 1;

/// Keys Claude Code reads at the top of a `SKILL.md` that the pinned Rulesync writes only from a
/// `claudecode:` block.
const CLAUDE_KEYS: [&str; 12] = [
    "when_to_use",
    "allowed-tools",
    "disallowed-tools",
    "model",
    "effort",
    "argument-hint",
    "arguments",
    "context",
    "agent",
    "background",
    "shell",
    "paths",
];

/// What Rulesync needs in front of a rule that has nothing there. It names no files: Claude Code
/// would load a rule with a file list only when it meets one of them, and this one always applied.
const RULE_BLOCK: &[u8] = b"---\nroot: false\ntargets: [\"*\"]\n---\n";

/// Why a folder cannot be used at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// There is no folder at the path.
    Gone,
    /// It cannot be read.
    Unreadable,
    /// It is a client's own home, or lies in one.
    ClientHome,
    /// It has neither `skills/` nor `rules/`.
    NothingThere,
    /// It is a Rulesync source whose configuration reads other folders.
    OtherFolders,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ItemKind {
    Skill,
    Rule,
}

/// Where a rule that was limited to some files applies after the copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Everywhere {
    /// In every client.
    All,
    /// In Codex, which has one instructions file and no limits in it.
    Codex,
}

/// One skill or rule that is copied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub kind: ItemKind,
    /// The skill's folder, or the rule's file.
    pub name: String,
    pub files: Vec<FileDigest>,
    pub everywhere: Option<Everywhere>,
    /// Settings of a skill that do not reach the copy.
    pub dropped: Vec<&'static str>,
    /// The one client the item asks for.
    pub only: Option<Client>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// A key, token or sign-in file, or a skill that holds one; `detail` names the file in it.
    Credential,
    Hooks,
    Mcp,
    Link,
    /// A folder in `skills/` without a `SKILL.md`.
    NoSkillFile,
    /// A `SKILL.md` without a name or a description.
    NoDescription,
    /// Another skill of the folder has the same `name`; `detail` names its folder.
    SameName,
    /// The settings at the top do not read; `detail` names the one that does not, when known.
    Unreadable,
    TooLarge,
    /// An output ADE does not write: a loop, an output style, a scheduled task.
    Unsupported,
    /// Meant for clients other than the two that get the copy.
    OtherClient,
    /// Neither a skill nor a rule.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    /// The path in the folder, never content.
    pub item: String,
    pub why: Why,
    pub detail: Option<String>,
}

/// What ADE read in a folder.
pub struct Reading {
    files: Vec<Copied>,
    /// The hash that names the copy and joins the revision (1.6).
    pub hash: String,
    /// Sorted by kind and name.
    pub items: Vec<Item>,
    pub left_out: Vec<LeftOut>,
}

/// Reads the folder a person named. `homes` are the clients' own homes and ADE's data folder. The
/// folder is only read, and every file passes the credential guard first.
pub fn read(fs: &dyn HomeFs, folder: &Path, homes: &[PathBuf]) -> Result<Reading, Refusal> {
    locate(fs, folder, homes).map(|tree| read_tree(fs, &tree))
}

fn is_dir(fs: &dyn HomeFs, path: &Path) -> bool {
    fs.metadata(path)
        .is_ok_and(|meta| meta.kind == EntryKind::Dir)
}

/// The folder that holds `skills/` and `rules/`: the one named, or the `.rulesync` in it.
fn locate(fs: &dyn HomeFs, folder: &Path, homes: &[PathBuf]) -> Result<PathBuf, Refusal> {
    let root = fs.canonicalize(folder).map_err(|_| Refusal::Unreadable)?;
    match fs.metadata(&root) {
        Ok(meta) if meta.kind == EntryKind::Dir => {}
        Ok(_) => return Err(Refusal::NothingThere),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(Refusal::Gone),
        Err(_) => return Err(Refusal::Unreadable),
    }
    if homes
        .iter()
        .filter_map(|home| fs.canonicalize(home).ok())
        .any(|home| root.starts_with(home))
    {
        return Err(Refusal::ClientHome);
    }
    let rulesync = root.join(".rulesync");
    let tree = if is_dir(fs, &rulesync) {
        if ["rulesync.jsonc", "rulesync.json"]
            .iter()
            .any(|name| fs.metadata(&root.join(name)).is_ok())
        {
            let source = LayerSource::read(fs, &root).map_err(|_| Refusal::Unreadable)?;
            let roots = source.his_roots();
            if roots.invalid || roots.roots != [rulesync.clone()] {
                return Err(Refusal::OtherFolders);
            }
        }
        rulesync
    } else {
        root
    };
    if !["skills", "rules"]
        .iter()
        .any(|name| is_dir(fs, &tree.join(name)))
    {
        return Err(Refusal::NothingThere);
    }
    fs.read_dir(&tree).map_err(|_| Refusal::Unreadable)?;
    Ok(tree)
}

fn read_tree(fs: &dyn HomeFs, tree: &Path) -> Reading {
    let (found, refused) = snapshot::rules_and_skills(fs, tree);
    let mut left_out: Vec<LeftOut> = refused
        .into_iter()
        .map(|refused| named(fs, tree, refused))
        .collect();
    others(fs, tree, &mut left_out);

    let mut groups: BTreeMap<String, Vec<Copied>> = BTreeMap::new();
    for file in found {
        let mut parts = file.rel.splitn(3, '/');
        if let (Some(top), Some(name)) = (parts.next(), parts.next()) {
            groups
                .entry(format!("{top}/{name}"))
                .or_default()
                .push(file);
        }
    }
    let mut judged = Vec::new();
    let mut titles = Vec::new();
    for (key, mut group) in groups {
        let item = match key.strip_prefix("skills/") {
            Some(name) => skill(name, &group).map(|(item, title)| {
                titles.push(Titled {
                    folder: name.to_owned(),
                    title,
                    only: item.only,
                });
                item
            }),
            None => rule(&mut group),
        };
        judged.push((key, group, item));
    }
    let taken = same_name(&titles);
    let mut files = Vec::new();
    let mut items = Vec::new();
    for (key, mut group, item) in judged {
        let other = key.strip_prefix("skills/").and_then(|name| taken.get(name));
        let item = match (item, other) {
            (Ok(_), Some(other)) => Err((Why::SameName, Some(other.clone()))),
            (item, _) => item,
        };
        match item {
            Ok(item) => {
                items.push(item);
                files.append(&mut group);
            }
            Err((mut why, mut detail)) => {
                // The whole skill is named once, by the reason its `SKILL.md` was left out for.
                let inside = format!("{key}/");
                if why == Why::NoSkillFile
                    && let Some(main) = left_out
                        .iter()
                        .find(|left| left.item == format!("{inside}SKILL.md"))
                {
                    why = main.why;
                    detail.clone_from(&main.detail);
                }
                left_out.retain(|left| !left.item.starts_with(&inside));
                left_out.push(LeftOut {
                    item: key,
                    why,
                    detail,
                });
            }
        }
    }
    for left in &mut left_out {
        if let Some(skill) = left.item.strip_suffix("/SKILL.md") {
            left.item = skill.to_owned();
        }
    }
    items.sort_by(|left, right| (left.kind, &left.name).cmp(&(right.kind, &right.name)));
    left_out.sort_by(|left, right| left.item.cmp(&right.item));
    Reading {
        hash: dir_hash(&files.iter().map(digest).collect::<Vec<_>>()),
        files,
        items,
        left_out,
    }
}

/// A skill that can be copied, and the `name` Rulesync takes for its folder in the account.
struct Titled {
    folder: String,
    title: String,
    only: Option<Client>,
}

/// Skills whose name another one has for the same client, with the folder of the one that stays:
/// an account holds one folder per name. The folder called like the name stays, else the first.
/// Names that differ only in case are one, as their folders are on a usual macOS disk.
fn same_name(skills: &[Titled]) -> BTreeMap<String, String> {
    let mut order: Vec<&Titled> = skills.iter().collect();
    order.sort_by_key(|skill| skill.folder != skill.title);
    let mut stay: Vec<&Titled> = Vec::new();
    let mut taken = BTreeMap::new();
    for skill in order {
        let other = stay.iter().find(|other| {
            other.title.to_lowercase() == skill.title.to_lowercase()
                && (other.only.is_none() || skill.only.is_none() || other.only == skill.only)
        });
        match other {
            Some(other) => {
                taken.insert(skill.folder.clone(), other.folder.clone());
            }
            None => stay.push(skill),
        }
    }
    taken
}

fn digest(file: &Copied) -> FileDigest {
    FileDigest {
        path: file.rel.clone(),
        mode: hashed_mode(file.mode),
        sha256: sha256_hex(&file.bytes),
    }
}

/// The digests of an item's files, by their paths inside the item.
fn inner(group: &[Copied]) -> Vec<FileDigest> {
    group
        .iter()
        .map(|file| {
            let mut digest = digest(file);
            if let Some(inner) = file.rel.splitn(3, '/').nth(2) {
                digest.path = inner.to_owned();
            }
            digest
        })
        .collect()
}

fn named(fs: &dyn HomeFs, tree: &Path, refused: RefusedItem) -> LeftOut {
    let mut detail = None;
    let why = match refused.why {
        RefusedWhy::Credential(_) => {
            let name = refused.item.rsplit('/').next().unwrap_or_default();
            if refused_name(name).is_none() {
                detail = snapshot::credential_inside(fs, &tree.join(&refused.item), 0)
                    .map(|(path, _)| path);
            }
            if refused_name(name).is_some() || detail.is_some() {
                Why::Credential
            } else {
                Why::Unreadable
            }
        }
        RefusedWhy::Link => Why::Link,
        RefusedWhy::TooLarge => Why::TooLarge,
        RefusedWhy::Invalid => Why::Unreadable,
        RefusedWhy::ClaudeChannel | RefusedWhy::QwenChannel | RefusedWhy::ScheduledTask => {
            Why::Unsupported
        }
        RefusedWhy::OutsideSource if refused.item == "mcp.json" => Why::Mcp,
        RefusedWhy::OutsideSource if refused.item == "hooks.json" => Why::Hooks,
        RefusedWhy::OutsideSource => Why::Other,
        RefusedWhy::QwenMcpBlock | RefusedWhy::ToolScopedMcp | RefusedWhy::LiteralSecret { .. } => {
            Why::Mcp
        }
    };
    LeftOut {
        item: refused.item,
        why,
        detail,
    }
}

/// What a snapshot passes over in silence: the MCP and hooks files, and entries of `skills/` and
/// `rules/` that are no skill and no rule.
fn others(fs: &dyn HomeFs, tree: &Path, left_out: &mut Vec<LeftOut>) {
    let mut add = |item: String, why| {
        left_out.push(LeftOut {
            item,
            why,
            detail: None,
        });
    };
    for (name, why) in [("mcp.jsonc", Why::Mcp), ("hooks.jsonc", Why::Hooks)] {
        if fs.metadata(&tree.join(name)).is_ok() {
            add(name.to_owned(), why);
        }
    }
    for top in ["skills", "rules"] {
        let dir = tree.join(top);
        if !is_dir(fs, &dir) {
            continue;
        }
        for entry in fs.read_dir(&dir).unwrap_or_default() {
            let name = entry.text();
            let taken = match entry.kind {
                EntryKind::Link => true,
                EntryKind::Dir => top == "skills",
                EntryKind::File => top == "rules" && name.ends_with(".md"),
                EntryKind::Other => false,
            };
            if !taken && refused_name(&name).is_none() {
                add(format!("{top}/{name}"), Why::Other);
            }
        }
    }
}

type Refused = (Why, Option<String>);

#[derive(Clone, Copy)]
enum Shape {
    Text,
    Flag,
    Texts,
    TextOrTexts,
    Block,
    TextOrBlock,
}

impl Shape {
    fn fits(self, value: &Value) -> bool {
        let texts = || {
            value
                .as_array()
                .is_some_and(|items| items.iter().all(Value::is_string))
        };
        match self {
            Shape::Text => value.is_string(),
            Shape::Flag => value.is_boolean(),
            Shape::Texts => texts(),
            Shape::TextOrTexts => value.is_string() || texts(),
            Shape::Block => value.is_object(),
            Shape::TextOrBlock => value.is_string() || value.is_object(),
        }
    }
}

/// The settings the pinned Rulesync checks. It fails the whole run on one of another type, such as
/// `globs: "**/*.ts"` where a list is asked for.
const RULE_SHAPE: [(&str, Shape); 6] = [
    ("root", Shape::Flag),
    ("localRoot", Shape::Flag),
    ("targets", Shape::Texts),
    ("description", Shape::Text),
    ("globs", Shape::Texts),
    ("claudecode", Shape::Block),
];
const RULE_CLAUDE_SHAPE: [(&str, Shape); 1] = [("paths", Shape::Texts)];
const SKILL_SHAPE: [(&str, Shape); 7] = [
    ("targets", Shape::Texts),
    ("disable-model-invocation", Shape::Flag),
    ("user-invocable", Shape::Flag),
    ("license", Shape::Text),
    ("compatibility", Shape::TextOrBlock),
    ("metadata", Shape::Block),
    ("claudecode", Shape::Block),
];
const SKILL_CLAUDE_SHAPE: [(&str, Shape); 12] = [
    ("when_to_use", Shape::Text),
    ("allowed-tools", Shape::TextOrTexts),
    ("disallowed-tools", Shape::TextOrTexts),
    ("model", Shape::Text),
    ("effort", Shape::Text),
    ("argument-hint", Shape::Text),
    ("arguments", Shape::TextOrTexts),
    ("context", Shape::Text),
    ("agent", Shape::Text),
    ("background", Shape::Flag),
    ("shell", Shape::Text),
    ("paths", Shape::TextOrTexts),
];

/// A setting with a value. Rulesync drops an empty one before it looks at the types.
fn set<'v>(front: &'v Map<String, Value>, name: &str) -> Option<&'v Value> {
    front.get(name).filter(|value| !value.is_null())
}

fn block<'v>(front: &'v Map<String, Value>, name: &str) -> Option<&'v Map<String, Value>> {
    front.get(name).and_then(Value::as_object)
}

fn misfit(front: &Map<String, Value>, shapes: &[(&str, Shape)]) -> Option<String> {
    shapes
        .iter()
        .find(|(name, shape)| set(front, name).is_some_and(|value| !shape.fits(value)))
        .map(|(name, _)| (*name).to_owned())
}

/// The front matter as a map, with every checked setting of the type Rulesync asks for.
fn front_matter(
    bytes: &[u8],
    shapes: &[(&str, Shape)],
    claude: &[(&str, Shape)],
) -> Result<Option<Map<String, Value>>, Refused> {
    let front = match parse_front_matter(bytes) {
        Err(()) => return Err((Why::Unreadable, None)),
        Ok(None) => return Ok(None),
        Ok(Some(Value::Null)) => Map::new(),
        Ok(Some(Value::Object(front))) => front,
        Ok(Some(_)) => return Err((Why::Unreadable, None)),
    };
    let wrong = misfit(&front, shapes)
        .or_else(|| block(&front, "claudecode").and_then(|inner| misfit(inner, claude)));
    match wrong {
        Some(name) => Err((Why::Unreadable, Some(name))),
        None => Ok(Some(front)),
    }
}

/// Which of the two clients the item asks for: Claude Code, Codex. No list, or `*`, is both.
fn reaches(front: &Map<String, Value>) -> (bool, bool) {
    let Some(targets) = set(front, "targets").and_then(Value::as_array) else {
        return (true, true);
    };
    let asks = |client: Client| {
        targets
            .iter()
            .filter_map(Value::as_str)
            .any(|name| name == "*" || name == client.rulesync_target())
    };
    (asks(Client::ClaudeCode), asks(Client::Codex))
}

fn only(reaches: (bool, bool)) -> Result<Option<Client>, Refused> {
    match reaches {
        (true, true) => Ok(None),
        (true, false) => Ok(Some(Client::ClaudeCode)),
        (false, true) => Ok(Some(Client::Codex)),
        (false, false) => Err((Why::OtherClient, None)),
    }
}

/// The skill, and the `name` it gives itself.
fn skill(name: &str, group: &[Copied]) -> Result<(Item, String), Refused> {
    let main = group
        .iter()
        .find(|file| file.rel == format!("skills/{name}/SKILL.md"))
        .ok_or((Why::NoSkillFile, None))?;
    let front = front_matter(&main.bytes, &SKILL_SHAPE, &SKILL_CLAUDE_SHAPE)?
        .ok_or((Why::NoDescription, None))?;
    let claude = block(&front, "claudecode");
    if set(&front, "hooks").is_some() || claude.is_some_and(|inner| set(inner, "hooks").is_some()) {
        return Err((Why::Hooks, None));
    }
    let text = |key: &str| front.get(key).and_then(Value::as_str);
    let (Some(title), Some(_)) = (text("name"), text("description")) else {
        return Err((Why::NoDescription, None));
    };
    // Rulesync takes the name for a folder and refuses the run when it cannot be one.
    if matches!(title, "" | "." | "..")
        || title.contains(['/', '\\'])
        || title.ends_with(['.', ' '])
    {
        return Err((Why::Unreadable, Some("name".to_owned())));
    }
    if let Some(odd) = group.iter().find(|file| !is_plain_relative(&file.rel)) {
        return Err((Why::Unreadable, Some(odd.rel.clone())));
    }
    let reaches = reaches(&front);
    let only = only(reaches)?;
    let item = Item {
        kind: ItemKind::Skill,
        name: name.to_owned(),
        files: inner(group),
        everywhere: None,
        dropped: CLAUDE_KEYS
            .into_iter()
            .filter(|key| {
                reaches.0
                    && set(&front, key).is_some()
                    && claude.is_none_or(|inner| set(inner, key).is_none())
            })
            .collect(),
        only,
    };
    Ok((item, title.to_owned()))
}

/// A rule without a block at the top gets the one Rulesync needs, in the copy only.
fn rule(group: &mut [Copied]) -> Result<Item, Refused> {
    let [file] = group else {
        return Err((Why::Unreadable, None));
    };
    let name = file
        .rel
        .strip_prefix("rules/")
        .unwrap_or(&file.rel)
        .to_owned();
    if !is_plain_relative(&file.rel) {
        return Err((Why::Unreadable, Some(name)));
    }
    if parse_front_matter(&file.bytes) == Ok(None) {
        let body = file
            .bytes
            .strip_prefix(b"\xEF\xBB\xBF")
            .unwrap_or(&file.bytes);
        file.bytes = [RULE_BLOCK, body].concat();
    }
    let front = front_matter(&file.bytes, &RULE_SHAPE, &RULE_CLAUDE_SHAPE)?.unwrap_or_default();
    // A personal root file of a project: Rulesync has no place for it in a home.
    if front.get("localRoot") == Some(&Value::Bool(true)) {
        return Err((Why::Unsupported, None));
    }
    let reaches = reaches(&front);
    let only = only(reaches)?;
    Ok(Item {
        kind: ItemKind::Rule,
        name,
        files: vec![digest(file)],
        everywhere: everywhere(&front, reaches),
        dropped: Vec::new(),
        only,
    })
}

/// Claude Code keeps a limit given as `globs` or `claudecode.paths` and loses a plain `paths`;
/// Codex reads one file and keeps none.
fn everywhere(front: &Map<String, Value>, (claude, codex): (bool, bool)) -> Option<Everywhere> {
    if front.get("root") == Some(&Value::Bool(true)) {
        return None;
    }
    let globs: Vec<&str> = front
        .get("globs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let kept = block(front, "claudecode").is_some_and(|inner| set(inner, "paths").is_some());
    let plain = set(front, "paths").is_some();
    let narrow = globs
        .iter()
        .any(|glob| !matches!(*glob, "**/*" | "*" | "**"));
    let limited = kept || plain || narrow;
    let lost = plain && !kept && !narrow;
    if !limited {
        None
    } else if lost || !claude {
        Some(Everywhere::All)
    } else if codex {
        Some(Everywhere::Codex)
    } else {
        None
    }
}

/// One copy ADE keeps, and the folder it was made from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub hash: String,
    pub folder: String,
    /// When the person confirmed it, in milliseconds. It stays with the copy on the way back.
    pub approved_at: i64,
}

impl Kept {
    fn to_json(&self) -> Value {
        json!({"hash": self.hash, "folder": self.folder, "approved_at": self.approved_at})
    }

    fn from_json(value: &Value) -> Option<Self> {
        Some(Kept {
            hash: value
                .get("hash")?
                .as_str()
                .filter(|hash| is_hash(hash))?
                .to_owned(),
            folder: value.get("folder")?.as_str()?.to_owned(),
            approved_at: value.get("approved_at")?.as_i64()?,
        })
    }
}

/// What the person confirmed, one for the machine. The previous copy is kept for the way back.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Approval {
    /// The copy the created homes get; `None` after the person switched it off.
    pub current: Option<Kept>,
    pub previous: Option<Kept>,
}

impl Approval {
    /// The revision that gives the homes the current copy (1.6): the source commit, and the copy's
    /// hash when it is on.
    pub fn revision(&self, commit: &str) -> String {
        match &self.current {
            Some(kept) => format!("{commit}+{}", kept.hash),
            None => commit.to_owned(),
        }
    }
}

/// The copy a revision read, if any.
pub fn copy_of(revision: &str) -> Option<&str> {
    revision.split_once('+').map(|(_, hash)| hash)
}

fn is_hash(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// `<data>/owner-source/`: the copies, one folder per hash, and `state.json`.
pub struct Store {
    root: PathBuf,
    projection: PathBuf,
    paths: Arc<dyn Paths>,
}

impl Store {
    /// `data` is ADE's data folder.
    pub fn new(data: &Path, paths: Arc<dyn Paths>) -> Self {
        Store {
            root: data.join(FOLDER),
            projection: data.join("projection"),
            paths,
        }
    }

    /// `None` when nobody ever approved a folder on this machine.
    pub fn read(&self) -> Result<Option<Approval>, ProjectionError> {
        let failed = || ProjectionError::new(Reason::Io, FOLDER);
        let bytes = match std::fs::read(self.root.join(STATE)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(failed()),
        };
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| failed())?;
        if value.get("format").and_then(Value::as_u64) != Some(FORMAT) {
            return Err(failed());
        }
        let kept = |name: &str| match value.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(kept) => Kept::from_json(kept).map(Some).ok_or_else(failed),
        };
        Ok(Some(Approval {
            current: kept("current")?,
            previous: kept("previous")?,
        }))
    }

    fn write(&self, approval: &Approval) -> Result<(), ProjectionError> {
        let failed = || ProjectionError::new(Reason::Io, FOLDER);
        self.paths
            .ensure_private_dir(&self.root)
            .map_err(|_| failed())?;
        let temporary = self.root.join("state.json.tmp");
        let _ = std::fs::remove_file(&temporary);
        let mut file = self
            .paths
            .create_private_file(&temporary)
            .map_err(|_| failed())?;
        let text = json!({
            "format": FORMAT,
            "current": approval.current.as_ref().map(Kept::to_json),
            "previous": approval.previous.as_ref().map(Kept::to_json),
        })
        .to_string();
        file.write_all(text.as_bytes()).map_err(|_| failed())?;
        self.paths.sync_file(&file).map_err(|_| failed())?;
        drop(file);
        // Every decision after the first replaces the file, which `durable_rename` refuses.
        std::fs::rename(&temporary, self.root.join(STATE)).map_err(|_| failed())?;
        self.paths.sync_dir(&self.root).map_err(|_| failed())
    }

    fn copy(&self, hash: &str) -> Result<PathBuf, ProjectionError> {
        if is_hash(hash) {
            Ok(self.root.join(hash))
        } else {
            Err(ProjectionError::new(Reason::Source, FOLDER))
        }
    }

    /// The input roots a revision names: its copy, or none. The engine hashes the copy again and
    /// refuses one that is not what the revision says.
    pub fn roots(&self, revision: &str) -> Result<Vec<OwnerRoot>, ProjectionError> {
        let Some(hash) = copy_of(revision) else {
            return Ok(Vec::new());
        };
        let tree = self.copy(hash)?;
        Ok(vec![OwnerRoot {
            approved: tree.clone(),
            tree,
        }])
    }

    /// The items of a kept copy, for the difference with the folder as it is now.
    pub fn items(&self, kept: &Kept) -> Result<Vec<Item>, ProjectionError> {
        let fs = StdFs::new(Arc::clone(&self.paths));
        let tree = self.copy(&kept.hash)?;
        if !is_dir(&fs, &tree) {
            return Err(ProjectionError::new(Reason::Source, FOLDER));
        }
        let tree = fs
            .canonicalize(&tree)
            .map_err(|_| ProjectionError::new(Reason::Io, FOLDER))?;
        Ok(read_tree(&fs, &tree).items)
    }

    /// Records what the person confirmed: the copy is written first, then named as the current one,
    /// and the current one before becomes the previous. `at` is the time of the confirmation.
    pub fn approve(&self, folder: &str, reading: &Reading, at: i64) -> Result<(), ProjectionError> {
        self.keep(reading)?;
        let mut approval = self.read()?.unwrap_or_default();
        let kept = Kept {
            hash: reading.hash.clone(),
            folder: folder.to_owned(),
            approved_at: at,
        };
        if let Some(before) = approval.current.replace(kept)
            && before.hash != reading.hash
        {
            approval.previous = Some(before);
        }
        self.write(&approval)
    }

    /// Swaps the current and the previous copy, so a second call undoes the first. False when there
    /// is no previous copy.
    pub fn back(&self) -> Result<bool, ProjectionError> {
        let mut approval = self.read()?.unwrap_or_default();
        if approval.previous.is_none() {
            return Ok(false);
        }
        std::mem::swap(&mut approval.current, &mut approval.previous);
        self.write(&approval).map(|()| true)
    }

    /// Switches the copy off; what was current becomes the way back. False when it is off already.
    pub fn off(&self) -> Result<bool, ProjectionError> {
        let mut approval = self.read()?.unwrap_or_default();
        if approval.current.is_none() {
            return Ok(false);
        }
        approval.previous = approval.current.take();
        self.write(&approval).map(|()| true)
    }

    /// The bytes that were read go into the copy: the folder is not read a second time.
    fn keep(&self, reading: &Reading) -> Result<(), ProjectionError> {
        let failed = || ProjectionError::new(Reason::Io, FOLDER);
        let copy = self.copy(&reading.hash)?;
        if copy.is_dir() {
            return Ok(());
        }
        let staged = self.root.join(format!("{}.new", reading.hash));
        self.paths
            .ensure_private_dir(&self.root)
            .map_err(|_| failed())?;
        // Left by a stop while an earlier copy was written.
        if staged.exists() {
            std::fs::remove_dir_all(&staged).map_err(|_| failed())?;
        }
        self.paths
            .ensure_private_dir(&staged)
            .map_err(|_| failed())?;
        for file in &reading.files {
            snapshot::write(&staged.join(&file.rel), file).map_err(|_| failed())?;
        }
        self.paths
            .durable_rename(&staged, &copy)
            .map_err(|_| failed())
    }

    /// Removes the copies nothing names any more. Kept are the current and the previous one, and
    /// each one a kept manifest, waiting work or a pause would write again.
    pub fn prune(&self) -> Result<(), ProjectionError> {
        let failed = || ProjectionError::new(Reason::Io, FOLDER);
        let approval = self.read()?.unwrap_or_default();
        let mut kept: BTreeSet<String> = [approval.current, approval.previous]
            .into_iter()
            .flatten()
            .map(|kept| kept.hash)
            .collect();
        let manifests = ManifestStore::new(self.projection.clone(), Arc::clone(&self.paths));
        let states = StateStore::new(self.projection.clone(), Arc::clone(&self.paths));
        for account in names(&self.projection).map_err(|_| failed())? {
            if account_component(&account).is_err() {
                continue;
            }
            let mut revisions = Vec::new();
            for n in manifests.list(&account)? {
                revisions.push(manifests.read(&account, n)?.revision);
            }
            let state = states.read(&account)?;
            if let Some(Pending::Apply(revision)) = state.pending {
                revisions.push(revision);
            }
            revisions.extend(state.pause.and_then(|pause| pause.revision));
            revisions.extend(states.read_activating(&account));
            kept.extend(
                revisions
                    .iter()
                    .filter_map(|revision| copy_of(revision))
                    .map(str::to_owned),
            );
        }
        for name in names(&self.root).map_err(|_| failed())? {
            let copy = name.strip_suffix(".new").unwrap_or(&name);
            if is_hash(copy) && !kept.contains(&name) {
                std::fs::remove_dir_all(self.root.join(&name)).map_err(|_| failed())?;
            }
        }
        Ok(())
    }
}

fn names(dir: &Path) -> io::Result<Vec<String>> {
    match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
            .collect(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests;
