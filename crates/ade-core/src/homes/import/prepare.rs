//! After the owner selects: the files of the allowlist are read once each, after the per-path
//! check, and become a [`Preview`]. Approving the preview copies the bytes it holds into ADE's
//! source, so nothing is read twice and the owner sees what is copied.

use std::{
    collections::BTreeSet,
    fmt, io,
    path::{Path, PathBuf},
};

use super::{
    Code, Home, ImportError, SkipWhy, Skipped,
    gate::{Gate, Name},
    inventory::{claude_json_path, root_rules_name, shared_skills_dir},
    parse::{self, Settings},
};
use crate::homes::{
    Client, HomeFs, Reason,
    fs::EntryKind,
    guard::Guard,
    snapshot::{Copied, skill_folder},
    source::{Change, RefusedItem, RefusedWhy, ReviseError, SourceRepo, check_item},
};

/// What the owner selected from the inventory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    /// `CLAUDE.md` or `AGENTS.md`, as one rule of the source.
    pub root_rules: bool,
    /// Names under `rules/` (Claude Code).
    pub rules: Vec<String>,
    /// Names under the home's `skills/`.
    pub skills: Vec<String>,
    /// Names under `~/.agents/skills/` (Codex), selected on the owner's word only.
    pub shared_skills: Vec<String>,
    /// A workspace `.mcp.json` the owner named (Claude Code).
    pub workspace_mcp: Option<PathBuf>,
    /// Read the configuration files for the retained settings.
    pub settings: bool,
}

/// What the importer matches against: ADE's catalogue servers, and the reasoning efforts the
/// selected Codex model advertises.
pub struct Catalogue<'a> {
    /// The ids of the catalogue's MCP servers.
    pub servers: &'a BTreeSet<String>,
    /// The efforts the model named in `config.toml` advertises (`None`: the default model).
    pub efforts: &'a dyn Fn(Option<&str>) -> Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemPreview {
    /// The item in the source, such as `rules/claude-md.md`.
    pub item: String,
    /// The name in the home.
    pub from: String,
    pub bytes: usize,
    /// The source already holds this item.
    pub collides: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilePreview {
    /// The path inside the skill folder.
    pub name: String,
    pub bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillPreview {
    /// The item in the source, `skills/<name>`.
    pub item: String,
    pub files: Vec<FilePreview>,
    /// Entries of the folder that are listed and not copied.
    pub skipped: Vec<Skipped>,
    pub collides: bool,
}

/// A file that could not be used: its name and a code, never a piece of its content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub file: String,
    pub code: Code,
}

struct Staged {
    item: String,
    rel: String,
    bytes: Vec<u8>,
}

/// Prints sizes, never the bytes.
impl fmt::Debug for Staged {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Staged")
            .field("item", &self.item)
            .field("bytes", &self.bytes.len())
            .finish()
    }
}

#[derive(Debug)]
pub struct Preview {
    pub client: Client,
    pub home: PathBuf,
    pub rules: Vec<ItemPreview>,
    pub skills: Vec<SkillPreview>,
    /// The retained settings; `settings.mcp` lists every candidate server, and the owner's
    /// approval decides which of them are kept.
    pub settings: Settings,
    /// Refused or skipped by name: credential names, links, files the source does not take.
    pub skipped: Vec<Skipped>,
    pub problems: Vec<Problem>,
    staged: Vec<Staged>,
}

/// The owner's approval of a preview.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Approval {
    /// Items to copy: `rules/<name>.md` or `skills/<name>`.
    pub items: BTreeSet<String>,
    /// Approved items the source already holds, which are replaced.
    pub replace: BTreeSet<String>,
    /// Labels of the servers to keep.
    pub mcp: BTreeSet<String>,
}

impl Approval {
    /// Everything the preview lists, except a replacement of an item the source already holds.
    pub fn all_new(preview: &Preview) -> Self {
        Approval {
            items: preview
                .rules
                .iter()
                .map(|rule| (rule.item.clone(), rule.collides))
                .chain(
                    preview
                        .skills
                        .iter()
                        .map(|skill| (skill.item.clone(), skill.collides)),
                )
                .filter(|(_, collides)| !collides)
                .map(|(item, _)| item)
                .collect(),
            replace: BTreeSet::new(),
            mcp: preview
                .settings
                .mcp
                .iter()
                .map(|entry| entry.label.clone())
                .collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Imported {
    /// The source revision, `None` when nothing was copied.
    pub revision: Option<String>,
    pub copied: Vec<String>,
    /// The retained settings with the approved servers only.
    pub settings: Settings,
}

fn plain_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', ':'])
}

fn source_item_exists(fs: &dyn HomeFs, repo: &SourceRepo<'_>, item: &str) -> bool {
    fs.metadata(&repo.dir().join(".rulesync").join(item))
        .is_ok()
}

/// Reads one file once, bounded, from the path the gate resolved.
fn read(
    fs: &dyn HomeFs,
    gate: &Gate<'_>,
    listed: &Path,
    name: Name,
    file: &str,
) -> Result<Option<Vec<u8>>, ImportError> {
    if fs.metadata(listed).is_err() {
        return Ok(None);
    }
    let resolved = gate
        .admit(listed, name)
        .map_err(|refusal| refusal.error(file))?;
    match fs.read(&resolved, super::FILE_LIMIT) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            Err(ImportError::new(Code::TooLarge, file))
        }
        Err(_) => Err(ImportError::new(Code::Unreadable, file)),
    }
}

struct Builder<'a> {
    home: &'a Home<'a>,
    repo: &'a SourceRepo<'a>,
    preview: Preview,
}

impl Builder<'_> {
    fn stage(&mut self, item: &str, rel: String, bytes: Vec<u8>) {
        self.preview.staged.push(Staged {
            item: item.to_owned(),
            rel,
            bytes,
        });
    }

    fn taken(&self, item: &str) -> bool {
        self.preview.rules.iter().any(|rule| rule.item == item)
            || self.preview.skills.iter().any(|skill| skill.item == item)
    }

    fn duplicate(&mut self, item: &str) {
        self.preview.skipped.push(Skipped {
            item: item.to_owned(),
            why: SkipWhy::Duplicate,
        });
    }

    fn rule(&mut self, gate: &Gate<'_>, listed: &Path, from: &str, item: String, name: Name) {
        if self.taken(&item) {
            return self.duplicate(&item);
        }
        let bytes = match read(self.home.fs, gate, listed, name, from) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => {
                return self.preview.problems.push(Problem {
                    file: from.to_owned(),
                    code: Code::Unreadable,
                });
            }
            Err(error) => {
                return self.preview.skipped.push(Skipped {
                    item: from.to_owned(),
                    why: skip_of(error.code),
                });
            }
        };
        let rel = format!(".rulesync/{item}");
        let refused = check_item(&rel, &bytes);
        if !refused.is_empty() {
            self.preview
                .skipped
                .extend(refused.into_iter().map(Skipped::from));
            return;
        }
        self.preview.rules.push(ItemPreview {
            item: item.clone(),
            from: from.to_owned(),
            bytes: bytes.len(),
            collides: source_item_exists(self.home.fs, self.repo, &item),
        });
        self.stage(&item, rel, bytes);
    }

    fn skill(&mut self, gate: &Gate<'_>, listed: &Path, name: &str) {
        let item = format!("skills/{name}");
        if self.taken(&item) {
            return self.duplicate(&item);
        }
        let fs = self.home.fs;
        let resolved = match gate.admit(listed, Name::Any) {
            Ok(resolved) => resolved,
            Err(refusal) => {
                return self.preview.skipped.push(Skipped {
                    item,
                    why: refusal.skip_why(),
                });
            }
        };
        if fs.metadata(&resolved).map(|meta| meta.kind).ok() != Some(EntryKind::Dir) {
            return self.preview.problems.push(Problem {
                file: item,
                code: Code::Unreadable,
            });
        }
        let guard = Guard::new(fs, &resolved);
        let mut copied: Vec<Copied> = Vec::new();
        let mut skipped: Vec<RefusedItem> = Vec::new();
        skill_folder(
            &guard,
            fs,
            &resolved,
            &item,
            0,
            super::FILE_LIMIT as usize,
            &mut copied,
            &mut skipped,
        );
        let main = format!("{item}/SKILL.md");
        let verdict = match copied.iter().find(|file| file.rel == main) {
            Some(file) => check_item(&format!(".rulesync/{}", file.rel), &file.bytes),
            None => vec![RefusedItem {
                item: item.clone(),
                why: RefusedWhy::Invalid,
            }],
        };
        if !verdict.is_empty() {
            self.preview
                .skipped
                .extend(verdict.into_iter().map(Skipped::from));
            return;
        }
        let prefix = format!("{item}/");
        let files = copied
            .iter()
            .map(|file| FilePreview {
                name: file
                    .rel
                    .strip_prefix(&prefix)
                    .unwrap_or(&file.rel)
                    .to_owned(),
                bytes: file.bytes.len(),
            })
            .collect();
        self.preview.skills.push(SkillPreview {
            item: item.clone(),
            files,
            skipped: skipped.into_iter().map(Skipped::from).collect(),
            collides: source_item_exists(fs, self.repo, &item),
        });
        for file in copied {
            self.stage(&item, format!(".rulesync/{}", file.rel), file.bytes);
        }
    }

    fn problem(&mut self, file: &str, code: Code) {
        self.preview.problems.push(Problem {
            file: file.to_owned(),
            code,
        });
    }

    /// Reads one configuration file and hands its bytes to `parse`. A file that is not there is
    /// not a problem; one that cannot be used is listed by name and code.
    fn config<T>(
        &mut self,
        gate: &Gate<'_>,
        path: &Path,
        name: &'static str,
        parse: impl FnOnce(&[u8]) -> Result<T, Code>,
    ) -> Option<T> {
        match read(self.home.fs, gate, path, Name::Exact(name), name) {
            Ok(Some(bytes)) => match parse(&bytes) {
                Ok(parsed) => Some(parsed),
                Err(code) => {
                    self.problem(name, code);
                    None
                }
            },
            Ok(None) => None,
            Err(error) => {
                self.problem(name, error.code);
                None
            }
        }
    }
}

fn skip_of(code: Code) -> SkipWhy {
    match code {
        Code::OutsideRoots => SkipWhy::OutsideRoots,
        Code::Credential => SkipWhy::Refused(RefusedWhy::Credential("a credential file")),
        Code::TooLarge => SkipWhy::Refused(RefusedWhy::TooLarge),
        Code::NotAllowlisted => SkipWhy::Refused(RefusedWhy::OutsideSource),
        _ => SkipWhy::Refused(RefusedWhy::Invalid),
    }
}

/// Reads what the owner selected and builds the preview. Writes nothing.
pub fn prepare(
    request: &Home<'_>,
    selection: &Selection,
    catalogue: &Catalogue<'_>,
    repo: &SourceRepo<'_>,
) -> Result<Preview, ImportError> {
    request.check()?;
    let fs = request.fs;
    let home = request.home;
    let gate = request.gate();
    let mut builder = Builder {
        home: request,
        repo,
        preview: Preview {
            client: request.client,
            home: home.to_owned(),
            rules: Vec::new(),
            skills: Vec::new(),
            settings: Settings::default(),
            skipped: Vec::new(),
            problems: Vec::new(),
            staged: Vec::new(),
        },
    };

    if selection.root_rules {
        let name = root_rules_name(request.client);
        let item = match request.client {
            Client::Codex => "rules/agents-md.md",
            _ => "rules/claude-md.md",
        };
        builder.rule(
            &gate,
            &home.join(name),
            name,
            item.to_owned(),
            Name::Exact(name),
        );
    }
    for name in &selection.rules {
        if request.client != Client::ClaudeCode || !plain_name(name) {
            return Err(ImportError::new(Code::NotAllowlisted, name.clone()));
        }
        builder.rule(
            &gate,
            &home.join("rules").join(name),
            &format!("rules/{name}"),
            format!("rules/{name}"),
            Name::Markdown,
        );
    }
    for name in &selection.skills {
        if !plain_name(name) {
            return Err(ImportError::new(Code::NotAllowlisted, name.clone()));
        }
        builder.skill(&gate, &home.join("skills").join(name), name);
    }
    if !selection.shared_skills.is_empty() {
        if request.client != Client::Codex {
            return Err(ImportError::new(Code::NotAllowlisted, ".agents/skills"));
        }
        // The folder the owner selected is approved for its own entries.
        let shared = shared_skills_dir(request.user_home);
        let shared_gate = Gate::new(
            fs,
            std::iter::once(shared.as_path())
                .chain(request.approved_roots.iter().map(PathBuf::as_path)),
        );
        for name in &selection.shared_skills {
            if !plain_name(name) {
                return Err(ImportError::new(Code::NotAllowlisted, name.clone()));
            }
            builder.skill(&shared_gate, &shared.join(name), name);
        }
    }

    if selection.settings {
        let mut files = Vec::new();
        match request.client {
            Client::ClaudeCode => {
                let flag = builder.config(
                    &gate,
                    &home.join("settings.json"),
                    "settings.json",
                    parse::claude_settings,
                );
                let json = claude_json_path(home, request.user_home, request.claude_json_in_home);
                // The matching `.claude.json` is named by the contract: its own folder is
                // approved for it alone.
                let json_gate = Gate::new(fs, std::iter::once(json.parent().unwrap_or(home)));
                let from_json =
                    builder.config(&json_gate, &json, ".claude.json", parse::claude_json);
                let (json_flag, servers) = from_json.unwrap_or((None, Vec::new()));
                builder.preview.settings.show_turn_duration = flag.flatten().or(json_flag);
                files.push((".claude.json", servers));
                if let Some(path) = &selection.workspace_mcp {
                    let folder = path.parent().unwrap_or(home);
                    let mcp_gate = Gate::new(fs, std::iter::once(folder));
                    if let Some(servers) =
                        builder.config(&mcp_gate, path, ".mcp.json", parse::mcp_json)
                    {
                        files.push((".mcp.json", servers));
                    }
                }
            }
            Client::Codex => {
                let efforts = catalogue.efforts;
                let kept =
                    builder.config(&gate, &home.join("config.toml"), "config.toml", |bytes| {
                        parse::codex_config(bytes, efforts)
                    });
                if let Some(kept) = kept {
                    builder.preview.settings.model_reasoning_effort = kept.effort;
                    builder.preview.settings.model_reasoning_summary = kept.summary;
                    files.push(("config.toml", kept.servers));
                }
            }
            _ => {}
        }
        builder.preview.settings.mcp = parse::label(files, catalogue.servers);
    }
    Ok(builder.preview)
}

impl Preview {
    /// Copies the approved rules and skills, byte for byte, into ADE's source as one revision and
    /// returns the settings with the approved servers. A colliding item is replaced only when the
    /// owner approved replacing it; the collision is checked again here, against the source as it
    /// is now. Nothing is written when any item is refused.
    pub fn commit(
        &self,
        fs: &dyn HomeFs,
        repo: &SourceRepo<'_>,
        approval: &Approval,
    ) -> Result<Imported, ImportError> {
        let listed = |item: &str| {
            self.rules.iter().any(|rule| rule.item == item)
                || self.skills.iter().any(|skill| skill.item == item)
        };
        for item in approval.items.iter().chain(&approval.replace) {
            if !listed(item) {
                return Err(ImportError::new(Code::NotAllowlisted, item.clone()));
            }
        }
        let mut settings = self.settings.clone();
        for label in &approval.mcp {
            if !settings.mcp.iter().any(|entry| &entry.label == label) {
                return Err(ImportError::new(Code::NotAllowlisted, label.clone()));
            }
        }
        settings
            .mcp
            .retain(|entry| approval.mcp.contains(&entry.label));

        let mut change = Change {
            message: format!("Import of a {} home", client_name(self.client)),
            ..Change::default()
        };
        for item in &approval.items {
            let replaces = source_item_exists(fs, repo, item);
            if replaces && !approval.replace.contains(item) {
                return Err(ImportError::new(Code::Collision, item.clone()));
            }
            let put: Vec<(String, Vec<u8>)> = self
                .staged
                .iter()
                .filter(|staged| &staged.item == item)
                .map(|staged| (staged.rel.clone(), staged.bytes.clone()))
                .collect();
            if replaces && item.starts_with("skills/") {
                // The old folder goes whole: each of its files the new one lacks is removed, and
                // the files of the new one are put over the rest.
                let base = format!(".rulesync/{item}");
                let mut old = Vec::new();
                files_below(fs, &repo.dir().join(&base), &base, 0, &mut old);
                change.remove.extend(
                    old.into_iter()
                        .filter(|rel| !put.iter().any(|(kept, _)| kept == rel)),
                );
            }
            change.put.extend(put);
        }
        let copied: Vec<String> = approval.items.iter().cloned().collect();
        if change.put.is_empty() {
            return Ok(Imported {
                revision: None,
                copied,
                settings,
            });
        }
        let revision = repo.revise(&change).map_err(|error| match error {
            ReviseError::Refused(items) => ImportError::new(
                Code::Refused,
                items
                    .first()
                    .map(|item| item.item.clone())
                    .unwrap_or_default(),
            ),
            ReviseError::Failed(failure) => ImportError::new(
                if failure.reason == Reason::Io {
                    Code::Io
                } else {
                    Code::Source
                },
                failure.item.unwrap_or_else(|| "source".to_owned()),
            ),
        })?;
        Ok(Imported {
            revision: Some(revision),
            copied,
            settings,
        })
    }
}

/// The regular files below `dir` in ADE's own source, as paths relative to the repository.
fn files_below(fs: &dyn HomeFs, dir: &Path, rel: &str, depth: usize, out: &mut Vec<String>) {
    let Ok(entries) = fs.read_dir(dir) else {
        return;
    };
    for entry in entries {
        let name = entry.text();
        match entry.kind {
            EntryKind::File => out.push(format!("{rel}/{name}")),
            EntryKind::Dir if depth < 16 => {
                files_below(
                    fs,
                    &dir.join(&entry.name),
                    &format!("{rel}/{name}"),
                    depth + 1,
                    out,
                );
            }
            _ => {}
        }
    }
}

fn client_name(client: Client) -> &'static str {
    match client {
        Client::Codex => "Codex",
        _ => "Claude Code",
    }
}
