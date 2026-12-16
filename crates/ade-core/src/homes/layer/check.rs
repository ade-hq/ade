//! The check, per item (1.5): after each layer change ADE generates in scratch what his Rulesync
//! run should produce, with his roots after the layer, his targets and his features, in global
//! mode where his homes are plain homes, and compares it with what his homes hold.
//!
//! For each layer item and home the result is `present` only when the output came from the layer
//! item: the home holds the expected file or skill directory and his roots define no item of that
//! name. An item his roots also define is `changed` and named as his; so is a path that holds
//! something else (another Rulesync version's formatting or an edit: ADE does not guess which).
//! `missing` waits for a run of his. `unverified` is where the path is ambiguous: a project-scope
//! run, a home reached only through a link, a path the credential guard refuses.
//!
//! Codex folds rules into one `AGENTS.md`, so a layer rule is found there by its marker line
//! alone, and nothing else of the file is kept.
//!
//! His homes are only read, through [`HomeFs`] and the guard. The scratch run writes below ADE's
//! state folder, which is removed afterwards.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use ade_platform::Platform;

use super::{
    ItemKind, LayerItem, LayerItems, build::list_items, config::LayerSource, parse_marker,
};
use crate::homes::{
    Client, Feature, ProjectionError, Reason,
    fs::{EntryKind, HomeFs},
    guard::Guard,
    hashing::{FILE_LIMIT, Probe, probe_dir, probe_file},
    project::OwnerRoot,
    rows::{HomeClass, HomeSpec, OPENCODE_SCRATCH_RULES, OPENCODE_SCRATCH_SKILLS},
    rulesync::{self, GenerateRequest, Runtime},
    snapshot,
    source::{CONFIG, RefusedItem},
};

/// Why a result is not about the layer item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangedBy {
    /// His roots define an item of the same name, and his item wins.
    Owner,
    /// The path holds something other than the expected output.
    Content,
    /// A Codex rule's marker names another revision: his run has not happened since the change.
    Revision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unverified {
    /// His file says `global: false`: his run writes into a project, which ADE cannot see.
    ProjectScope,
    /// The home, or the path in it, is a link.
    Link,
    /// The credential guard refuses the path or an entry below it.
    Guard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemState {
    Present,
    Changed(ChangedBy),
    /// «ждёт запуска вашего Rulesync»: the causes are in 1.12.
    Missing,
    Unverified(Unverified),
}

/// One layer item in one home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemStatus {
    pub item: LayerItem,
    pub client: Client,
    pub state: ItemState,
    /// Where his run puts it: a file, a skill folder, or for a Codex rule the `AGENTS.md`.
    pub path: PathBuf,
    /// The item is folded into a file his Rulesync rewrites whole (a Codex rule).
    pub folded: bool,
}

/// A generated copy in one of his homes that may stay after the item left the layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remnant {
    pub item: LayerItem,
    pub client: Client,
    pub path: PathBuf,
    /// Folded into a file his run rewrites whole, so it goes at his next run; any other copy
    /// stays until a run of his with `delete` on, or until he deletes it by hand.
    pub folded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Checked {
    pub statuses: Vec<ItemStatus>,
    /// What his roots left out of the snapshot, by name and reason (1.6).
    pub left_out: Vec<RefusedItem>,
}

pub struct Checker<'a> {
    pub platform: &'a Platform,
    pub fs: &'a dyn HomeFs,
    pub runtime: &'a Runtime,
}

pub struct CheckRequest<'a> {
    /// The layer folder as his line names it.
    pub layer: &'a Path,
    pub revision: &'a str,
    pub items: &'a LayerItems,
    pub source: &'a LayerSource,
    /// His roots as the owner approved them, in his order.
    pub owner_roots: &'a [OwnerRoot],
    /// The OS user's home: where a global run of his reaches the plain homes.
    pub user_home: &'a Path,
}

/// Where a layer item lands, relative to the home a global run writes (section 2).
fn scratch_path(client: Client, item: &LayerItem) -> (String, bool) {
    let name = &item.name;
    match (item.kind, client) {
        (ItemKind::Skill, Client::ClaudeCode) => (format!(".claude/skills/{name}"), false),
        (ItemKind::Skill, Client::Codex) => (format!(".agents/skills/{name}"), false),
        (ItemKind::Skill, Client::QwenCode) => (format!(".qwen/skills/{name}"), false),
        (ItemKind::Skill, Client::Antigravity) => {
            (format!(".gemini/antigravity-cli/skills/{name}"), false)
        }
        (ItemKind::Skill, Client::OpenCode2) => {
            (format!("{OPENCODE_SCRATCH_SKILLS}/{name}"), false)
        }
        (ItemKind::Rule, Client::ClaudeCode) => (format!(".claude/rules/{name}.md"), false),
        (ItemKind::Rule, Client::Codex) => (".codex/AGENTS.md".to_owned(), true),
        (ItemKind::Rule, Client::QwenCode) => (format!(".qwen/rules/{name}.md"), false),
        (ItemKind::Rule, Client::Antigravity) => (format!(".gemini/config/rules/{name}.md"), false),
        (ItemKind::Rule, Client::OpenCode2) => {
            (format!("{OPENCODE_SCRATCH_RULES}/{name}.md"), false)
        }
    }
}

fn feature_of(item: &LayerItem) -> Feature {
    match item.kind {
        ItemKind::Rule => Feature::Rules,
        ItemKind::Skill => Feature::Skills,
    }
}

/// The plain home a global run of his reaches, and where `rel` lands in it.
fn live_path(client: Client, user_home: &Path, rel: &str) -> Option<(PathBuf, PathBuf)> {
    let spec = HomeSpec {
        client,
        class: HomeClass::AdoptedPlain,
        root: user_home.join(client.plain_home()),
        user_home: user_home.to_owned(),
    };
    spec.place(rel)
        .map(|placement| (placement.listed, placement.base))
}

/// Whether a component of `listed` below `base` is a link, the folder of the home included.
fn through_link(fs: &dyn HomeFs, user_home: &Path, listed: &Path) -> bool {
    let mut current = user_home.to_owned();
    listed
        .strip_prefix(user_home)
        .unwrap_or(Path::new(""))
        .components()
        .any(|component| {
            current.push(component);
            fs.metadata(&current)
                .is_ok_and(|meta| meta.kind == EntryKind::Link)
        })
}

enum Markers {
    Absent,
    Link,
    Refused,
    Found(Vec<(String, String)>),
}

/// The marker lines of a file, and nothing else of it.
fn markers(fs: &dyn HomeFs, base: &Path, path: &Path) -> Markers {
    match fs.metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Markers::Absent,
        Err(_) => return Markers::Refused,
        Ok(meta) if meta.kind == EntryKind::Link => return Markers::Link,
        Ok(meta) if meta.kind != EntryKind::File => return Markers::Refused,
        Ok(_) => {}
    }
    let Ok(resolved) = Guard::new(fs, base).admit(path) else {
        return Markers::Refused;
    };
    let Ok(bytes) = fs.read(&resolved, FILE_LIMIT) else {
        return Markers::Refused;
    };
    Markers::Found(
        bytes
            .split(|&byte| byte == b'\n')
            .filter_map(|line| std::str::from_utf8(line).ok())
            .filter_map(parse_marker)
            .map(|(rule, revision)| (rule.to_owned(), revision.to_owned()))
            .collect(),
    )
}

/// The names his roots define, in the snapshot of each root and among what the snapshot left out.
fn defined_by_him(
    fs: &dyn HomeFs,
    snapshots: &[snapshot::Snapshot],
) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut rules = BTreeSet::new();
    let mut skills = BTreeSet::new();
    for snapshot in snapshots {
        let held = list_items(fs, &snapshot.dir);
        rules.extend(held.rules);
        skills.extend(held.skills);
        for left in &snapshot.left_out {
            let mut parts = left.item.split('/');
            match (parts.next(), parts.next()) {
                (Some("rules"), Some(file)) => {
                    rules.insert(file.strip_suffix(".md").unwrap_or(file).to_owned());
                }
                (Some("skills"), Some(name)) => {
                    skills.insert(name.to_owned());
                }
                _ => {}
            }
        }
    }
    (rules, skills)
}

impl Checker<'_> {
    /// Generates in scratch and compares. `Missing` and `Unverified` results leave nothing to
    /// retry: ADE cannot see when his Rulesync runs, so the check runs again on the schedule of
    /// 1.9.
    pub fn check(&self, request: &CheckRequest<'_>) -> Result<Checked, ProjectionError> {
        if request.items.is_empty() {
            return Ok(Checked::default());
        }
        self.runtime.verify(self.fs)?;
        let paths = &self.platform.paths;
        let root = paths.dirs().state.join("layer-check");
        paths
            .ensure_private_dir(&root)
            .map_err(|_| ProjectionError::new(Reason::Io, "layer-check"))?;
        let run = root.join(uuid::Uuid::now_v7().simple().to_string());
        paths
            .ensure_private_dir(&run)
            .map_err(|_| ProjectionError::new(Reason::Io, "layer-check"))?;
        let result = self.run(request, &run);
        match std::fs::remove_dir_all(&run) {
            Ok(()) => result,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => result,
            Err(_) => Err(match result {
                Ok(_) => ProjectionError::new(Reason::Io, "layer-check cleanup"),
                Err(error) => error,
            }
            .with_cleanup(&["layer-check".to_owned()])),
        }
    }

    fn run(&self, request: &CheckRequest<'_>, run: &Path) -> Result<Checked, ProjectionError> {
        let io_error = |what: &str| ProjectionError::new(Reason::Io, what.to_owned());
        // His roots after the layer, read through the snapshot of 1.6: his item wins.
        let owner = run.join("owner");
        std::fs::create_dir(&owner).map_err(|_| io_error("owner"))?;
        // The layer is never his own tree, and a root that is absent is skipped, as Rulesync does
        // for every root after the first.
        let mut snapshots = Vec::new();
        let present = request.owner_roots.iter().filter(|root| {
            root.tree != request.layer
                && !self
                    .fs
                    .metadata(&root.tree)
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        });
        for (index, root) in present.enumerate() {
            snapshots.push(snapshot::take(
                self.fs,
                &root.tree,
                &root.approved,
                &owner.join(snapshot::folder(index)),
            )?);
        }
        let (his_rules, his_skills) = defined_by_him(self.fs, &snapshots);
        let mut input_roots = vec![request.layer.to_owned()];
        input_roots.extend(snapshots.iter().map(|snapshot| snapshot.dir.clone()));
        // His run's configuration is ADE's own here, so the output does not depend on what the
        // scratch folder happens to hold: no sweep, nothing preserved.
        let cwd = run.join("cwd");
        std::fs::create_dir(&cwd).map_err(|_| io_error("cwd"))?;
        std::fs::write(cwd.join("rulesync.jsonc"), CONFIG).map_err(|_| io_error("cwd"))?;

        let project_scope = request.source.project_scope();
        let mut statuses = Vec::new();
        for client in request.source.targets() {
            let features: Vec<Feature> = request
                .source
                .features_for(client)
                .into_iter()
                .filter(|feature| matches!(feature, Feature::Rules | Feature::Skills))
                .collect();
            let items: Vec<LayerItem> = request
                .items
                .list()
                .into_iter()
                .filter(|item| features.contains(&feature_of(item)))
                .collect();
            if items.is_empty() {
                continue;
            }
            let scratch = run.join(client.slug());
            if !project_scope {
                self.paths_ready(&scratch)?;
                rulesync::generate(
                    self.platform,
                    self.runtime,
                    &GenerateRequest {
                        client,
                        features: &features,
                        checkout: &cwd,
                        input_roots: &input_roots,
                        scratch: &scratch,
                    },
                )?;
            }
            for item in items {
                let his = match item.kind {
                    ItemKind::Rule => his_rules.contains(&item.name),
                    ItemKind::Skill => his_skills.contains(&item.name),
                };
                if let Some(status) =
                    self.status(request, client, item, his, project_scope, &scratch)?
                {
                    statuses.push(status);
                }
            }
        }
        statuses.sort_by(|a, b| (a.client, &a.item).cmp(&(b.client, &b.item)));
        Ok(Checked {
            statuses,
            left_out: snapshots
                .into_iter()
                .enumerate()
                .flat_map(|(index, snapshot)| {
                    snapshot.left_out.into_iter().map(move |mut item| {
                        if index > 0 {
                            item.item = format!("root{index}/{}", item.item);
                        }
                        item
                    })
                })
                .collect(),
        })
    }

    fn paths_ready(&self, scratch: &Path) -> Result<(), ProjectionError> {
        self.platform
            .paths
            .ensure_private_dir(scratch)
            .map_err(|_| ProjectionError::new(Reason::Io, "layer-check"))
    }

    /// The result for one item in one client's plain home; `None` where his run would not put the
    /// item there at all (the scratch run did not generate it).
    fn status(
        &self,
        request: &CheckRequest<'_>,
        client: Client,
        item: LayerItem,
        his: bool,
        project_scope: bool,
        scratch: &Path,
    ) -> Result<Option<ItemStatus>, ProjectionError> {
        let (rel, folded) = scratch_path(client, &item);
        let Some((listed, base)) = live_path(client, request.user_home, &rel) else {
            return Ok(None);
        };
        let done = |state| -> Result<Option<ItemStatus>, ProjectionError> {
            Ok(Some(ItemStatus {
                item: item.clone(),
                client,
                state,
                path: listed.clone(),
                folded,
            }))
        };
        if project_scope {
            return done(ItemState::Unverified(Unverified::ProjectScope));
        }
        if his {
            return done(ItemState::Changed(ChangedBy::Owner));
        }
        if through_link(self.fs, request.user_home, &listed) {
            return done(ItemState::Unverified(Unverified::Link));
        }
        let expected = scratch.join(&rel);
        if folded {
            // A Codex rule: the marker with the current revision, in the scratch `AGENTS.md`
            // first (his run would write it) and then in his home.
            let name = &item.name;
            let generated = matches!(
                markers(self.fs, scratch, &expected),
                Markers::Found(found) if found.iter().any(|(rule, _)| rule == name)
            );
            if !generated {
                return Ok(None);
            }
            return match markers(self.fs, &base, &listed) {
                Markers::Absent => done(ItemState::Missing),
                Markers::Link => done(ItemState::Unverified(Unverified::Link)),
                Markers::Refused => done(ItemState::Unverified(Unverified::Guard)),
                Markers::Found(found) => {
                    let mine = found.iter().filter(|(rule, _)| rule == name);
                    if mine
                        .clone()
                        .any(|(_, revision)| revision == request.revision)
                    {
                        done(ItemState::Present)
                    } else if mine.count() > 0 {
                        done(ItemState::Changed(ChangedBy::Revision))
                    } else {
                        done(ItemState::Missing)
                    }
                }
            };
        }
        let probe_of = |root: &Path, path: &Path| match item.kind {
            ItemKind::Skill => probe_dir(self.fs, root, path),
            ItemKind::Rule => probe_file(self.fs, root, path),
        };
        let wanted = match probe_of(scratch, &expected) {
            // His run would not generate this item for this client.
            Probe::Absent => return Ok(None),
            Probe::Present { hash, .. } => hash,
            Probe::Link | Probe::Blocked { .. } => {
                return Err(ProjectionError::new(Reason::Guard, rel));
            }
        };
        match probe_of(&base, &listed) {
            Probe::Absent => done(ItemState::Missing),
            Probe::Link => done(ItemState::Unverified(Unverified::Link)),
            Probe::Blocked { .. } => done(ItemState::Unverified(Unverified::Guard)),
            Probe::Present { hash, .. } if hash == wanted => done(ItemState::Present),
            Probe::Present { .. } => done(ItemState::Changed(ChangedBy::Content)),
        }
    }
}

/// Copies of removed items that his homes still hold (1.5, "Removed items may remain"): the
/// dialog lists them, and ADE never deletes them. Only what the last check saw as `present`, that
/// is, output that came from the layer item, is listed; an item of his of the same name never is.
pub fn leftovers(known: &[ItemStatus], removed: &LayerItems) -> Vec<Remnant> {
    known
        .iter()
        .filter(|status| status.state == ItemState::Present)
        .filter(|status| match status.item.kind {
            ItemKind::Rule => removed.rules.contains(&status.item.name),
            ItemKind::Skill => removed.skills.contains(&status.item.name),
        })
        .map(|status| Remnant {
            item: status.item.clone(),
            client: status.client,
            path: status.path.clone(),
            folded: status.folded,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::homes::rows::{Class, classify};

    #[test]
    fn every_expected_path_is_a_row_of_section_2() {
        for client in Client::REGISTERED {
            let rule = LayerItem {
                kind: ItemKind::Rule,
                name: "style".into(),
            };
            let (rel, folded) = scratch_path(client, &rule);
            assert_eq!(
                classify(client, &rel),
                Class::File(Feature::Rules),
                "{client:?}"
            );
            assert_eq!(folded, client == Client::Codex);
            let skill = LayerItem {
                kind: ItemKind::Skill,
                name: "demo".into(),
            };
            let (rel, folded) = scratch_path(client, &skill);
            assert!(!folded);
            assert_eq!(
                classify(client, &format!("{rel}/SKILL.md")),
                Class::SkillMember { dir: rel.clone() },
                "{client:?}"
            );
        }
    }

    #[test]
    fn a_skill_of_codex_lands_in_the_shared_folder_of_the_plain_home() {
        let home = Path::new("/srv/o");
        let (listed, base) = live_path(Client::Codex, home, ".agents/skills/demo").unwrap();
        assert_eq!(listed, home.join(".agents/skills/demo"));
        assert_eq!(base, home);
        let (listed, base) = live_path(Client::ClaudeCode, home, ".claude/rules/a.md").unwrap();
        assert_eq!(listed, home.join(".claude/rules/a.md"));
        assert_eq!(base, home.join(".claude"));
        let (listed, base) =
            live_path(Client::OpenCode2, home, ".config/opencode/memories/a.md").unwrap();
        assert_eq!(listed, home.join(".config/opencode/memories/a.md"));
        assert_eq!(base, home.join(".config/opencode"));
    }
}
