//! What the router's roles reread after a compaction, as ADE's own settings (import.md, Rereading;
//! control.md 7.4). Each path passes the check that `settings.set` makes. The import shows and
//! stores nothing from the files themselves.

use std::path::Path;

use ade_platform::{CanonicalPath, Paths};
use serde_json::Value;

use crate::{
    claude::compaction,
    store::{ProjectRecord, control::ProjectCompactionSettings},
    wire::{
        accounts::{
            AccountClient, ImportFileRefusal, ImportProjectReread, ImportRefusedFile,
            ImportRereadChoice, ImportRereadStatus, ImportRoleReread,
        },
        agents::AdapterRole,
        control::ControlRole,
    },
};

use super::{input::rows, plan::absolute_path};

const CORRECTIONS: &str = "CORRECTIONS.md";

/// The checkout whose settings the files go to.
pub(super) struct Checkout<'a> {
    pub paths: &'a dyn Paths,
    pub root: &'a CanonicalPath,
    pub settings: &'a ProjectCompactionSettings,
}

#[derive(Default)]
struct Files {
    /// The name the setting takes, beside the name the router's file has.
    usable: Vec<(String, String)>,
    refused: Vec<ImportRefusedFile>,
}

impl Checkout<'_> {
    /// The file as the setting names it: relative to the checkout, or absolute in the records
    /// folder the owner has approved.
    fn name(&self, source: &str) -> Result<String, ImportFileRefusal> {
        let path = absolute_path(source, self.paths.home())
            .and_then(|path| self.paths.canonicalize(&path).ok())
            .ok_or(ImportFileRefusal::Missing)?;
        let inside = self.paths.is_within(self.root, &path);
        let name = if inside {
            path.as_path()
                .strip_prefix(self.root.as_path())
                .ok()
                .and_then(Path::to_str)
                .ok_or(ImportFileRefusal::Missing)?
        } else {
            path.as_str()
        };
        if compaction::usable(self.paths, self.root, self.settings, name) {
            return Ok(name.to_owned());
        }
        let native = ["CLAUDE.md", ".claude/rules"].iter().any(|name| {
            self.paths
                .canonicalize(&self.root.as_path().join(name))
                .is_ok_and(|root| self.paths.is_within(&root, &path))
        });
        Err(if !inside {
            ImportFileRefusal::Outside
        } else if native {
            ImportFileRefusal::Native
        } else {
            ImportFileRefusal::Missing
        })
    }

    fn files<'b>(&self, sources: impl Iterator<Item = &'b str>) -> Files {
        let mut files = Files::default();
        for source in sources {
            match self.name(source) {
                Ok(name) if files.usable.iter().any(|(known, _)| *known == name) => {}
                Ok(name) => {
                    let own = Path::new(source).file_name().and_then(|name| name.to_str());
                    files.usable.push((name, own.unwrap_or_default().into()));
                }
                Err(reason) => files.refused.push(ImportRefusedFile {
                    file: source.into(),
                    reason,
                }),
            }
        }
        files
    }
}

/// The router's own rule for the file a role continues from.
fn continues_role(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let Some(stem) = name.strip_suffix(".md") else {
        return false;
    };
    matches!(stem, "restart" | "state" | "session-state")
        || stem.strip_suffix("-session-state").is_some_and(|prefix| {
            !prefix.is_empty()
                && prefix
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
        })
}

/// The role's two files out of the router's list. `control` takes them and turns the reread on
/// when both are chosen. `None` when the router lists nothing.
pub(super) fn role(
    checkout: &Checkout<'_>,
    source: &Value,
    choice: Option<&ImportRereadChoice>,
    row: &AdapterRole,
    control: &mut ControlRole,
) -> Option<ImportRoleReread> {
    let list = rows(source, "read");
    if list.is_empty() {
        return None;
    }
    let mut view = ImportRoleReread {
        status: ImportRereadStatus::Incomplete,
        client: row.client,
        files: vec![],
        corrections: control.corrections_path.clone(),
        restart: control.restart_path.clone(),
        limit: None,
        refused: vec![],
    };
    if row.client != AccountClient::ClaudeCode {
        view.status = ImportRereadStatus::ClientUnavailable;
        return Some(view);
    }
    if !compaction::standing(control, row.standing.is_some()) {
        view.status = ImportRereadStatus::SeatUnavailable;
        return Some(view);
    }
    // The owner has set this role up in ADE, its switch included.
    if view.corrections.is_some() && view.restart.is_some() {
        view.status = ImportRereadStatus::Kept;
        return Some(view);
    }
    let sources = list
        .iter()
        .filter_map(|entry| entry.as_str().or_else(|| entry["path"].as_str()));
    let Files { usable, refused } = checkout.files(sources);
    view.refused = refused;
    view.files = usable.iter().map(|(name, _)| name.clone()).collect();
    for own in [&view.corrections, &view.restart].into_iter().flatten() {
        if !view.files.contains(own) {
            view.files.push(own.clone());
        }
    }
    let first = |matches: &dyn Fn(&str) -> bool| {
        let file = usable.iter().find(|(_, own)| matches(own));
        file.map(|(name, _)| name.clone())
    };
    let chosen = |name: &Option<String>| name.clone().filter(|name| view.files.contains(name));
    let (corrections, restart) = match choice {
        Some(choice) => (chosen(&choice.corrections), chosen(&choice.restart)),
        None => (
            view.corrections
                .clone()
                .or_else(|| first(&|own| own == CORRECTIONS)),
            view.restart.clone().or_else(|| first(&continues_role)),
        ),
    };
    let mut next = control.clone();
    next.idle_compaction = corrections.is_some() && restart.is_some();
    next.corrections_path.clone_from(&corrections);
    next.restart_path.clone_from(&restart);
    view.corrections = corrections;
    view.restart = restart;
    view.limit = compaction::limit(checkout.settings, Some(&next));
    if view.limit.is_some() {
        view.status = ImportRereadStatus::TooLong;
        return Some(view);
    }
    if next.idle_compaction {
        view.status = ImportRereadStatus::Enabled;
    }
    *control = next;
    Some(view)
}

/// The project's rule files and decisions beside those ADE has, and the settings with the
/// router's. `None` when the router names neither. `roles` are the project's roles that reread
/// files once the import is done.
pub(super) fn project(
    checkout: &Checkout<'_>,
    source: &Value,
    record: &ProjectRecord,
    roles: &[ControlRole],
) -> Option<(ImportProjectReread, ProjectCompactionSettings)> {
    let sources = rows(source, "rules").iter();
    let Files {
        usable,
        mut refused,
    } = checkout.files(sources.filter_map(|rule| rule["path"].as_str()));
    let mut next = checkout.settings.clone();
    if !usable.is_empty() {
        next.rule_paths = usable.into_iter().map(|(name, _)| name).collect();
    }
    if let Some(file) = source["decisions"].as_str() {
        let markdown = Path::new(file)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("md"));
        let name = if markdown {
            checkout.name(file)
        } else {
            Err(ImportFileRefusal::NotMarkdown)
        };
        match name {
            Ok(name) => next.decisions_path = Some(name),
            Err(reason) => refused.push(ImportRefusedFile {
                file: file.into(),
                reason,
            }),
        }
    }
    let differs = next != *checkout.settings;
    if !differs && refused.is_empty() {
        return None;
    }
    // A role's own two files come first and leave less room for the project's.
    let limit = compaction::limit(&next, None)
        .into_iter()
        .chain(roles.iter().filter_map(|control| {
            let own = [&control.corrections_path, &control.restart_path];
            let limit = compaction::limit(&next, Some(control))?;
            Some(limit.saturating_sub(own.into_iter().flatten().count()))
        }))
        .min();
    let settings = checkout.settings;
    let view = ImportProjectReread {
        project_id: record.id.clone(),
        name: record.name.clone(),
        current_rules: settings.rule_paths.clone(),
        rules: next.rule_paths.clone(),
        current_decisions: settings.decisions_path.clone(),
        decisions: next.decisions_path.clone(),
        differs,
        limit,
        refused,
    };
    Some((view, next))
}
