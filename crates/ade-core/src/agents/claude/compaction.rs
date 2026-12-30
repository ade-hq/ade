//! Owner-selected context for Claude's compact hooks (control.md 7.4).

use std::{
    fs::File,
    io::{self, Cursor, Read, Seek, SeekFrom},
    path::Path,
};

use ade_platform::{CanonicalPath, Paths};
use serde::{Deserialize, Serialize};

use crate::{
    store::control::ProjectCompactionSettings,
    wire::{
        agents::AdapterRole,
        control::{CompactionContextResult, CompactionStatus, ControlRole, ControlSet},
    },
};

pub const KEEP: &str = "Keep the active task and worktree, current decisions and corrections, unresolved blockers, the last check and its result, and the next action.";
const BUDGET: usize = 9_000;
const POINTER_BUDGET: usize = 2_000;
const READ_BYTES: u64 = (BUDGET * 4) as u64;

/// How long a compaction in the transcript waits for its hook. The hooks of 811 recorded ones had
/// ended 1.7 s after it at the latest, and ADE's own exchange gives up after 2 s.
const HOOK_WAIT_MS: i64 = 10_000;

/// The half of a compaction that came first. Claude Code calls the hook and writes the row in
/// either order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Half {
    Hook,
    Row { read_at: i64 },
}

/// The hook got its answer.
pub(crate) fn hook_answered(half: &mut Option<Half>) {
    *half = match half {
        Some(Half::Row { .. }) => None,
        _ => Some(Half::Hook),
    };
}

/// Takes the compactions just read from the transcript. Returns when the last one without a hook
/// was read, once it has waited long enough or another one followed it.
pub(crate) fn rows_read(half: &mut Option<Half>, rows: u32, at: i64) -> Option<i64> {
    let mut missed = None;
    for _ in 0..rows {
        *half = match *half {
            Some(Half::Hook) => None,
            waiting => {
                if let Some(Half::Row { read_at }) = waiting {
                    missed = Some(read_at);
                }
                Some(Half::Row { read_at: at })
            }
        };
    }
    if let Some(Half::Row { read_at }) = *half
        && at.saturating_sub(read_at) >= HOOK_WAIT_MS
    {
        *half = None;
        missed = Some(read_at);
    }
    missed
}

/// Whether the role gets its files back after a compaction.
pub(crate) fn enabled(role: &AdapterRole) -> bool {
    role.control.as_ref().is_some_and(|control| {
        control.idle_compaction && standing(control, role.standing.is_some())
    })
}

pub(crate) fn standing(control: &ControlRole, has_standing_record: bool) -> bool {
    has_standing_record || !matches!(control.set, ControlSet::Worker | ControlSet::Reviewer)
}

pub(crate) fn validate_update<'a>(
    paths: &dyn Paths,
    checkout: &CanonicalPath,
    before: &ProjectCompactionSettings,
    after: &ProjectCompactionSettings,
    roles: impl IntoIterator<Item = (&'a ControlRole, &'a ControlRole)>,
) -> Result<(), &'static str> {
    if after.decisions_path.as_deref().is_some_and(|path| {
        !Path::new(path)
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("md"))
    }) {
        return Err("compaction_decisions_needs_markdown");
    }
    let shared = sources(after, None);
    let shared_units = pointer_units(&shared);
    if shared_units > POINTER_BUDGET {
        return Err("compaction_pointer_budget");
    }
    validate_sources(
        paths,
        checkout,
        before,
        after,
        &sources(before, None),
        &shared,
    )?;
    for (original, role) in roles {
        if role.idle_compaction && (role.restart_path.is_none() || role.corrections_path.is_none())
        {
            return Err("both_role_paths_required");
        }
        let files = role_sources(Some(role));
        if shared_units + pointer_units(&files) > POINTER_BUDGET {
            return Err("compaction_pointer_budget");
        }
        validate_sources(
            paths,
            checkout,
            before,
            after,
            &role_sources(Some(original)),
            &files,
        )?;
    }
    Ok(())
}

fn validate_sources(
    paths: &dyn Paths,
    checkout: &CanonicalPath,
    before: &ProjectCompactionSettings,
    after: &ProjectCompactionSettings,
    previous: &[Source<'_>],
    proposed: &[Source<'_>],
) -> Result<(), &'static str> {
    for source in proposed {
        let retained = previous
            .iter()
            .any(|old| old.path == source.path && old.excerpt == source.excerpt);
        let must_open = !retained
            || (before.records_directory != after.records_directory
                && usable(paths, checkout, before, source.path));
        if must_open && !usable(paths, checkout, after, source.path) {
            return Err("compaction_path_not_allowed");
        }
    }
    Ok(())
}

/// How many of the files fit by their names, in the order a role gets them. `None` when all do.
pub(crate) fn limit(
    settings: &ProjectCompactionSettings,
    role: Option<&ControlRole>,
) -> Option<usize> {
    let sources = sources(settings, role);
    let fits = |count: &usize| pointer_units(&sources[..*count]) <= POINTER_BUDGET;
    let most = (0..=sources.len()).rev().find(fits).unwrap_or_default();
    (most < sources.len()).then_some(most)
}

/// Whether the project can name this file as a source.
pub(crate) fn usable(
    paths: &dyn Paths,
    checkout: &CanonicalPath,
    settings: &ProjectCompactionSettings,
    name: &str,
) -> bool {
    open(paths, checkout, settings, name).is_ok()
}

pub(crate) fn approved_directory(paths: &dyn Paths, path: &str) -> io::Result<String> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return Err(denied());
    }
    let path = paths.canonicalize(path).map_err(io::Error::other)?;
    if !path.as_path().is_dir() || path.as_path().parent().is_none() {
        return Err(denied());
    }
    Ok(path.as_str().to_owned())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Excerpt {
    Head,
    Corrections,
    HeadAndTail,
    Latest,
}

struct Source<'a> {
    title: &'static str,
    path: &'a str,
    excerpt: Excerpt,
    role: bool,
}

impl Source<'_> {
    fn heading(&self) -> String {
        format!("\n## {} ({})\n", self.title, self.path)
    }
}

fn role_sources(role: Option<&ControlRole>) -> Vec<Source<'_>> {
    role.into_iter()
        .flat_map(|role| {
            [
                (
                    "Corrections",
                    role.corrections_path.as_deref(),
                    Excerpt::Corrections,
                ),
                (
                    "Restart",
                    role.restart_path.as_deref(),
                    Excerpt::HeadAndTail,
                ),
            ]
            .into_iter()
            .filter_map(|(title, path, excerpt)| {
                Some(Source {
                    title,
                    path: path?,
                    excerpt,
                    role: true,
                })
            })
        })
        .collect()
}

fn sources<'a>(
    settings: &'a ProjectCompactionSettings,
    role: Option<&'a ControlRole>,
) -> Vec<Source<'a>> {
    let mut files = role_sources(role);
    files.extend(settings.rule_paths.iter().map(|path| Source {
        title: "Supplemental rule",
        path,
        excerpt: Excerpt::Head,
        role: false,
    }));
    if let Some(path) = &settings.decisions_path {
        files.push(Source {
            title: "Latest decisions",
            path,
            excerpt: Excerpt::Latest,
            role: false,
        });
    }
    files
}

fn pointer_units(files: &[Source<'_>]) -> usize {
    files
        .iter()
        .map(|source| units(&source.heading()) + units(OMITTED))
        .sum()
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

fn take_units(text: &str, limit: usize) -> &str {
    let mut remaining = limit;
    for (offset, character) in text.char_indices() {
        let Some(next) = remaining.checked_sub(character.len_utf16()) else {
            return &text[..offset];
        };
        remaining = next;
    }
    text
}

fn tail_units(text: &str, limit: usize) -> &str {
    let mut remaining = limit;
    for (offset, character) in text.char_indices().rev() {
        let Some(next) = remaining.checked_sub(character.len_utf16()) else {
            return &text[offset + character.len_utf8()..];
        };
        remaining = next;
    }
    text
}

fn denied() -> io::Error {
    io::Error::from(io::ErrorKind::PermissionDenied)
}

pub(super) fn open(
    paths: &dyn Paths,
    checkout: &CanonicalPath,
    settings: &ProjectCompactionSettings,
    name: &str,
) -> io::Result<File> {
    let still_canonical = |stored: &Path| {
        paths
            .canonicalize(stored)
            .ok()
            .filter(|path| path.as_path() == stored)
    };
    if name.is_empty()
        || name.chars().any(char::is_control)
        || still_canonical(checkout.as_path()).is_none()
    {
        return Err(denied());
    }
    let configured = Path::new(name);
    let path = paths
        .canonicalize(&checkout.as_path().join(configured))
        .map_err(io::Error::other)?;
    let records = settings.records_directory.as_deref().map(Path::new);
    let within_root = || {
        still_canonical(checkout.as_path()).is_some_and(|root| paths.is_within(&root, &path))
            || (configured.is_absolute()
                && records
                    .and_then(still_canonical)
                    .is_some_and(|root| paths.is_within(&root, &path)))
    };
    let checkout_source = |name| paths.canonicalize(&checkout.as_path().join(name)).ok();
    if !within_root()
        || checkout_source("CLAUDE.md").is_some_and(|root| paths.is_within(&root, &path))
    {
        return Err(denied());
    }
    let mut file = ade_platform::open_regular_canonical(&path)?;
    if !within_root() {
        return Err(denied());
    }
    if checkout_source(".claude/rules").is_some_and(|root| paths.is_within(&root, &path)) {
        let mut header = Vec::new();
        (&mut file).take(4096).read_to_end(&mut header)?;
        let header = String::from_utf8_lossy(&header);
        let scoped = header.lines().next() == Some("---")
            && header
                .lines()
                .skip(1)
                .take_while(|line| *line != "---")
                .any(|line| line.starts_with("paths:"));
        if !scoped {
            return Err(denied());
        }
        file.rewind()?;
    }
    Ok(file)
}

const OMITTED: &str = "\nRead the omitted section of the file above before resuming work.\n";
const MISSING: &str = "File unavailable.\n";

pub(crate) fn reread(
    paths: &dyn Paths,
    checkout: &CanonicalPath,
    settings: &ProjectCompactionSettings,
    role: &ControlRole,
    protected: (&[String], &[String]),
) -> CompactionContextResult {
    let files = sources(settings, Some(role));
    let mut text = if role.set == ControlSet::Pm {
        format!("{}\n", crate::strictness::text::RECORD_DECISIONS)
    } else {
        String::new()
    };
    let Some(mut remaining) = BUDGET.checked_sub(pointer_units(&files) + units(&text)) else {
        return CompactionContextResult {
            status: CompactionStatus::Unavailable,
            text: None,
        };
    };
    let mut available = 0;
    let mut partial = false;
    for source in files {
        text.push_str(&source.heading());
        let budget = if source.title == "Corrections" && role.restart_path.is_some() {
            remaining / 2
        } else {
            remaining
        };
        let approved = if source.role {
            protected.1
        } else {
            protected.0
        };
        let from_discovery = approved.iter().any(|path| path == source.path);
        let read = if from_discovery {
            super::memory::snapshot(paths, checkout, source.path).and_then(|bytes| {
                let len = bytes.len() as u64;
                excerpt(Cursor::new(bytes), len, source.excerpt, budget)
            })
        } else {
            open(paths, checkout, settings, source.path).and_then(|file| {
                use crate::wire::projects::MemoryState;
                match super::memory::checked_file(file) {
                    Ok(bytes) => {
                        let len = bytes.len() as u64;
                        excerpt(Cursor::new(bytes), len, source.excerpt, budget)
                    }
                    // The owner can still name a large file manually. Apply the filter
                    // to what this bounded excerpt would actually send.
                    Err(MemoryState::TooLarge) => {
                        let file = open(paths, checkout, settings, source.path)?;
                        let len = file.metadata()?.len();
                        let (body, clipped) = excerpt(file, len, source.excerpt, budget)?;
                        if crate::handover::filter::looks_sensitive(&body) {
                            return Err(denied());
                        }
                        Ok((body, clipped))
                    }
                    Err(_) => Err(denied()),
                }
            })
        };
        match read {
            Ok((body, clipped)) => {
                available += 1;
                remaining -= units(&body);
                text.push_str(&body);
                if clipped {
                    text.push_str(OMITTED);
                    // Of the decisions the role gets only the latest, by design.
                    partial |= !matches!(source.excerpt, Excerpt::Latest);
                }
            }
            Err(_) => {
                text.push_str(MISSING);
                partial = true;
            }
        }
    }
    let status = if available == 0 {
        CompactionStatus::Unavailable
    } else if partial {
        CompactionStatus::Partial
    } else {
        CompactionStatus::Prepared
    };
    CompactionContextResult {
        status,
        text: Some(text),
    }
}

fn excerpt(
    mut file: impl Read + Seek,
    size: u64,
    mode: Excerpt,
    budget: usize,
) -> io::Result<(String, bool)> {
    let mut head = Vec::new();
    let mut tail = Vec::new();
    if !matches!(mode, Excerpt::Latest) || size <= READ_BYTES {
        (&mut file).take(READ_BYTES).read_to_end(&mut head)?;
    }
    let complete = (head.len() as u64) == size;
    let head = String::from_utf8_lossy(&head);
    if !complete && !matches!(mode, Excerpt::Head) {
        file.seek(SeekFrom::Start(size.saturating_sub(READ_BYTES)))?;
        file.take(READ_BYTES).read_to_end(&mut tail)?;
    }
    let tail = if complete {
        &head
    } else {
        &String::from_utf8_lossy(&tail)
    };
    let text = match mode {
        Excerpt::Head => take_units(&head, budget).to_owned(),
        Excerpt::Corrections | Excerpt::HeadAndTail if complete && units(&head) <= budget => {
            head.to_string()
        }
        Excerpt::Corrections | Excerpt::HeadAndTail if budget >= 5 => {
            let divisor = if matches!(mode, Excerpt::Corrections) {
                4
            } else {
                2
            };
            let head = take_units(&head, (budget - 5) / divisor);
            let tail = tail_units(tail, budget - 5 - units(head));
            format!("{head}\n...\n{tail}")
        }
        Excerpt::Corrections | Excerpt::HeadAndTail => take_units(&head, budget).to_owned(),
        Excerpt::Latest => {
            let recent = tail_units(tail, budget);
            let offset = tail.len() - recent.len();
            let starts_inside_line = if offset == 0 {
                !complete
            } else {
                tail.as_bytes()[offset - 1] != b'\n'
            };
            if starts_inside_line {
                recent
                    .split_once('\n')
                    .map_or("", |(_, rest)| rest)
                    .to_owned()
            } else {
                recent.to_owned()
            }
        }
    };
    let clipped = !complete || units(&head) > budget;
    Ok((text, clipped))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_compaction_without_its_hook_is_missed_in_either_order_of_the_two() {
        let late = HOOK_WAIT_MS;
        // The hook first, then its row; the next compaction the other way round.
        let mut half = None;
        hook_answered(&mut half);
        assert_eq!(rows_read(&mut half, 1, 0), None);
        assert_eq!(rows_read(&mut half, 1, 20), None);
        hook_answered(&mut half);
        assert_eq!(rows_read(&mut half, 0, 20 + late), None);
        assert_eq!(half, None);

        // No hook: missed once, when the wait is over, and the next one is not covered by it.
        assert_eq!(rows_read(&mut half, 1, 100), None);
        assert_eq!(rows_read(&mut half, 0, 99 + late), None);
        assert_eq!(rows_read(&mut half, 0, 100 + late), Some(100));
        assert_eq!(rows_read(&mut half, 0, 200 + late), None);

        // A second compaction ends the wait of the first and begins its own.
        assert_eq!(rows_read(&mut half, 1, 300), None);
        assert_eq!(rows_read(&mut half, 1, 400), Some(300));
        assert_eq!(half, Some(Half::Row { read_at: 400 }));
        hook_answered(&mut half);
        assert_eq!(rows_read(&mut half, 0, 400 + late), None);
    }
}
