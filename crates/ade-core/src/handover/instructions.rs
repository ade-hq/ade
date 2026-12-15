use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::Instant,
};

use crate::{
    claude::version_at_least,
    wire::agents::{
        AccountClient, AdapterHandoverInstructionFile as Entry,
        AdapterHandoverInstructionReason as Reason, AdapterHandoverInstructionState as State,
        AdapterHandoverUnavailable,
    },
};

use super::{
    cut_bytes,
    files::{self, FILE_LIMIT, Files},
    git_part::ReadGit,
};

const TOTAL: usize = 64 * 1024;
const CLAUDE_MAIN: [&str; 3] = ["CLAUDE.md", ".claude/CLAUDE.md", "CLAUDE.local.md"];
// The wire can show 64 files, including handover.md and the four other parts.
const MAX_FILES: usize = 59;
const MAX_LISTED: usize = 200;

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| !metadata.is_dir())
}

fn explicit(paths: &mut BTreeSet<PathBuf>, root: &Path, names: &[&str]) {
    paths.extend(
        names
            .iter()
            .map(|name| root.join(name))
            .filter(|path| exists(path)),
    );
}

fn rules(paths: &mut BTreeSet<PathBuf>, root: &Path, folder: &str) {
    let folder = root.join(folder);
    if files::directory(&folder).is_ok()
        && let Ok(entries) = fs::read_dir(folder)
    {
        paths.extend(
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "md") && exists(path)),
        );
    }
}

fn loaded(
    root: &Path,
    home: &Path,
    client: AccountClient,
    version: Option<&str>,
) -> BTreeSet<PathBuf> {
    let mut paths = BTreeSet::new();
    match client {
        AccountClient::ClaudeCode => {
            for folder in root.ancestors() {
                explicit(&mut paths, folder, &CLAUDE_MAIN);
                rules(&mut paths, folder, ".claude/rules");
            }
            paths.retain(|path| {
                path != &home.join(".claude/CLAUDE.md")
                    && !path.starts_with(home.join(".claude/rules"))
            });
            let has_claude = paths.iter().any(|path| {
                path.parent()
                    .is_none_or(|parent| !parent.ends_with(".claude/rules"))
            });
            if !has_claude && version.is_some_and(|version| version_at_least(version, (2, 1, 281)))
            {
                for folder in root.ancestors() {
                    explicit(&mut paths, folder, &["AGENTS.md", ".claude/AGENTS.md"]);
                }
            }
        }
        AccountClient::Codex => {
            if let Some(path) = ["AGENTS.override.md", "AGENTS.md"]
                .into_iter()
                .map(|name| root.join(name))
                .find(|path| exists(path))
            {
                paths.insert(path);
            }
        }
        AccountClient::QwenCode => {
            explicit(
                &mut paths,
                root,
                &["QWEN.md", "AGENTS.md", ".qwen/QWEN.local.md"],
            );
        }
        AccountClient::OpenCode2 => explicit(&mut paths, root, &["AGENTS.md"]),
        AccountClient::Antigravity => {
            for names in [
                ["AGENTS.md", "GEMINI.md"],
                [".agents/AGENTS.md", ".agents/GEMINI.md"],
            ] {
                if let Some(path) = names
                    .into_iter()
                    .map(|name| root.join(name))
                    .find(|path| exists(path))
                {
                    paths.insert(path);
                }
            }
            rules(&mut paths, root, ".agents/rules");
            rules(&mut paths, root, ".agent/rules");
        }
    }
    paths
}

fn tracked(git: &ReadGit<'_>) -> Result<BTreeMap<String, String>, AdapterHandoverUnavailable> {
    let bytes = git.required(&["ls-files", "-s", "-z"])?;
    Ok(bytes
        .split(|byte| *byte == 0)
        .filter_map(|line| {
            let (entry, path) = std::str::from_utf8(line).ok()?.split_once('\t')?;
            Some((path.to_owned(), entry.split_once(' ')?.0.to_owned()))
        })
        .collect())
}

fn listed(path: String, reason: Reason) -> Entry {
    Entry {
        path,
        state: State::Listed,
        reason: Some(reason),
        bytes: None,
    }
}

fn nested(path: &str) -> bool {
    let Some((folder, name)) = path.rsplit_once('/') else {
        return false;
    };
    let root_config = matches!(folder, ".claude" | ".qwen" | ".agents");
    let rule_folder = [".claude/rules", ".agents/rules", ".agent/rules"];
    (!root_config
        && matches!(
            name,
            "CLAUDE.md" | "AGENTS.md" | "AGENTS.override.md" | "QWEN.md" | "GEMINI.md"
        ))
        || (name.ends_with(".md")
            && rule_folder
                .iter()
                .any(|rule| folder.ends_with(rule) && folder != *rule))
}

pub(super) fn select(
    git: &ReadGit<'_>,
    home: &Path,
    from: (AccountClient, Option<&str>),
    to: (AccountClient, Option<&str>),
) -> Result<(Vec<Entry>, Files), AdapterHandoverUnavailable> {
    if from.0 == to.0 {
        return Ok((Vec::new(), Files::new()));
    }
    let tracked = tracked(git)?;
    let outgoing = loaded(git.root, home, from.0, from.1);
    let incoming = loaded(git.root, home, to.0, to.1);
    let mut entries = Vec::new();
    let mut copies = Files::new();
    let mut remaining = TOTAL;
    for path in outgoing.difference(&incoming) {
        if Instant::now() >= git.deadline {
            return Err(AdapterHandoverUnavailable::Timeout);
        }
        let Ok(relative) = path.strip_prefix(git.root) else {
            entries.push(listed(
                path.display().to_string(),
                Reason::OutsideRepository,
            ));
            continue;
        };
        let name = relative
            .iter()
            .map(|name| name.to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        let reason = if matches!(name.as_str(), "CLAUDE.local.md" | ".qwen/QWEN.local.md") {
            Some(Reason::Personal)
        } else {
            match tracked.get(&name).map(String::as_str) {
                Some("120000") => Some(Reason::Link),
                Some("100644" | "100755") => None,
                _ => {
                    let status = git.run(&["check-ignore", "-q", "--", &name])?.exit_code();
                    Some(if status == Some(0) {
                        Reason::Ignored
                    } else {
                        Reason::Untracked
                    })
                }
            }
        };
        if let Some(reason) = reason {
            entries.push(listed(name, reason));
            continue;
        }
        let Ok(mut file) = files::regular(git.root, relative) else {
            entries.push(listed(name, Reason::Link));
            continue;
        };
        let bound = remaining.min(FILE_LIMIT);
        let basename = name.replace('/', "__");
        if bound < 64 || copies.len() == MAX_FILES || basename.len() > 240 {
            entries.push(listed(name, Reason::OverLimit));
            continue;
        }
        // Read through the next line ending or UTF-8 character boundary around the cap.
        let mut bytes = Vec::new();
        let len = file
            .metadata()
            .map_err(|_| AdapterHandoverUnavailable::Unreadable)?
            .len();
        (&mut file)
            .take(bound as u64 + 4)
            .read_to_end(&mut bytes)
            .map_err(|_| AdapterHandoverUnavailable::Unreadable)?;
        let text = match std::str::from_utf8(&bytes) {
            Ok(text) => text,
            Err(error) if error.error_len().is_none() && (bytes.len() as u64) < len => {
                std::str::from_utf8(&bytes[..error.valid_up_to()])
                    .map_err(|_| AdapterHandoverUnavailable::Unreadable)?
            }
            Err(_) => return Err(AdapterHandoverUnavailable::Unreadable),
        };
        let (text, cut) = cut_bytes(text, len, bound);
        let size = text.len();
        remaining -= size;
        copies.insert(
            format!("instructions/{:02}-{basename}", copies.len() + 1),
            text,
        );
        entries.push(Entry {
            path: name,
            state: if cut { State::Cut } else { State::Copied },
            reason: None,
            bytes: Some(size as u64),
        });
    }
    entries.extend(
        tracked
            .keys()
            .filter(|path| nested(path))
            .map(|path| listed(path.clone(), Reason::Subfolder)),
    );
    entries.truncate(MAX_LISTED);
    Ok((entries, copies))
}
