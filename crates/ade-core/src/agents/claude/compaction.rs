//! Owner-selected context for Claude's compact hooks (control.md 7.4).

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

use crate::{
    store::control::ProjectCompactionSettings,
    wire::control::{CompactionContextResult, CompactionStatus, ControlRole, ControlSet},
};

pub const KEEP: &str = "Keep the active task and worktree, current decisions and corrections, unresolved blockers, the last check and its result, and the next action.";
const BUDGET: usize = 9_000;
const POINTER_BUDGET: usize = 2_000;
const READ_BYTES: u64 = (BUDGET * 4) as u64;

pub(crate) fn standing(control: &ControlRole, has_standing_record: bool) -> bool {
    has_standing_record || !matches!(control.set, ControlSet::Worker | ControlSet::Reviewer)
}

pub(crate) fn validate(
    checkout: &Path,
    settings: &ProjectCompactionSettings,
    role: Option<&ControlRole>,
) -> Result<(), &'static str> {
    if role.is_some_and(|role| {
        role.idle_compaction && (role.restart_path.is_none() || role.corrections_path.is_none())
    }) {
        return Err("both_role_paths_required");
    }
    if settings.decisions_path.as_deref().is_some_and(|path| {
        !Path::new(path)
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("md"))
    }) {
        return Err("compaction_decisions_needs_markdown");
    }
    let sources = sources(settings, role);
    if pointer_units(&sources) > POINTER_BUDGET {
        return Err("compaction_pointer_budget");
    }
    for source in sources {
        if open(checkout, settings, source.path).is_err() {
            return Err("compaction_path_not_allowed");
        }
    }
    Ok(())
}

pub(crate) fn approved_directory(path: &str) -> io::Result<String> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return Err(denied());
    }
    let path = path.canonicalize()?;
    if !path.is_dir() || path.parent().is_none() {
        return Err(denied());
    }
    path.to_str().map(str::to_owned).ok_or_else(denied)
}

#[derive(Clone, Copy)]
enum Excerpt {
    Head,
    HeadAndTail,
    Latest,
}

struct Source<'a> {
    title: &'static str,
    path: &'a str,
    excerpt: Excerpt,
}

impl Source<'_> {
    fn heading(&self) -> String {
        format!("\n## {} ({})\n", self.title, self.path)
    }
}

fn sources<'a>(
    settings: &'a ProjectCompactionSettings,
    role: Option<&'a ControlRole>,
) -> Vec<Source<'a>> {
    let mut files = Vec::new();
    if let Some(role) = role {
        files.extend(
            [
                (
                    "Corrections",
                    role.corrections_path.as_deref(),
                    Excerpt::Head,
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
                })
            }),
        );
    }
    files.extend(settings.rule_paths.iter().map(|path| Source {
        title: "Supplemental rule",
        path,
        excerpt: Excerpt::Head,
    }));
    if let Some(path) = &settings.decisions_path {
        files.push(Source {
            title: "Latest decisions",
            path,
            excerpt: Excerpt::Latest,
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

fn open(checkout: &Path, settings: &ProjectCompactionSettings, name: &str) -> io::Result<File> {
    if name.is_empty() || name.chars().any(char::is_control) || checkout.canonicalize()? != checkout
    {
        return Err(denied());
    }
    let configured = Path::new(name);
    let path = checkout.join(configured).canonicalize()?;
    let records = settings.records_directory.as_deref().map(Path::new);
    let within_root = |path: &Path| {
        path.starts_with(checkout)
            || (configured.is_absolute()
                && records.is_some_and(|root| {
                    path.starts_with(root)
                        && root.canonicalize().is_ok_and(|current| current == root)
                }))
    };
    if !within_root(&path) || path == checkout.join("CLAUDE.md") {
        return Err(denied());
    }
    let mut file = ade_platform::open_regular_canonical(&path)?;
    if !within_root(&path) {
        return Err(denied());
    }
    if path.starts_with(checkout.join(".claude/rules")) {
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
    checkout: &Path,
    settings: &ProjectCompactionSettings,
    role: &ControlRole,
) -> CompactionContextResult {
    let files = sources(settings, Some(role));
    let Some(mut remaining) = BUDGET.checked_sub(pointer_units(&files)) else {
        return CompactionContextResult {
            status: CompactionStatus::Unavailable,
            text: None,
        };
    };
    let mut text = String::new();
    let mut available = 0;
    let mut partial = false;
    for source in files {
        text.push_str(&source.heading());
        let budget = if source.title == "Corrections" && role.restart_path.is_some() {
            remaining / 2
        } else {
            remaining
        };
        match open(checkout, settings, source.path)
            .and_then(|file| excerpt(file, source.excerpt, budget))
        {
            Ok((body, clipped)) => {
                available += 1;
                remaining -= units(&body);
                text.push_str(&body);
                if clipped {
                    text.push_str(OMITTED);
                    partial = true;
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

fn excerpt(mut file: File, mode: Excerpt, budget: usize) -> io::Result<(String, bool)> {
    let size = file.metadata()?.len();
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
        Excerpt::HeadAndTail if complete && units(&head) <= budget => head.to_string(),
        Excerpt::HeadAndTail if budget >= 5 => {
            let head = take_units(&head, (budget - 5) / 2);
            let tail = tail_units(tail, budget - 5 - units(head));
            format!("{head}\n...\n{tail}")
        }
        Excerpt::HeadAndTail => take_units(&head, budget).to_owned(),
        Excerpt::Latest => tail_units(tail, budget)
            .lines()
            .rev()
            .collect::<Vec<_>>()
            .join("\n"),
    };
    let clipped = !complete || units(&head) > budget;
    Ok((text, clipped))
}
