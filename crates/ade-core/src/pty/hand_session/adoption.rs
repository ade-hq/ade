//! On-demand transcript selection for adopting a live plain terminal.

use std::{collections::BTreeSet, io, ops::Deref, time::SystemTime};

use chrono::Datelike;

use super::*;
use crate::pty::Manager;

#[derive(PartialEq, Eq)]
pub(in crate::pty) struct PlainAgent {
    pub client: AccountClient,
    pub home: PathBuf,
    pub foreground: ForegroundSession,
}

impl PlainAgent {
    pub(in crate::pty) fn read(process: &Running) -> Option<ObservedAgent> {
        let monitor = process.hand_session.as_ref()?;
        let foreground = process.control.foreground_session()?;
        // The watch owns the association with this exact foreground process.
        // Read the two fields together and release the watch before scanning.
        let watch = monitor.watch.lock().expect("hand session watch poisoned");
        let observed = watch
            .current
            .as_ref()
            .filter(|_| watch.process.as_ref() == Some(&foreground))?;
        Some(ObservedAgent {
            agent: Self {
                client: observed.client,
                home: observed.home.clone(),
                foreground,
            },
            directory: observed.directory.clone(),
            registration: observed.registration.clone(),
        })
    }

    pub(in crate::pty) fn transcripts(&self) -> io::Result<Vec<RecentTranscript>> {
        let cwd = &self.foreground.cwd;
        let mut transcripts = Vec::new();
        match self.client {
            AccountClient::ClaudeCode => {
                let root = self.home.join("projects");
                let encoded = cwd
                    .to_str()
                    .ok_or(io::ErrorKind::InvalidData)?
                    .chars()
                    .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
                    .collect::<String>();
                if real_directory(&root)? {
                    self.scan(&root, &root.join(encoded), &[], &mut transcripts)?;
                }
            }
            AccountClient::Codex => {
                let root = self.home.join("sessions");
                let cutoff = DateTime::<Utc>::from_timestamp_millis(self.foreground.started_ms)
                    .and_then(|start| start.date_naive().pred_opt())
                    .ok_or(io::ErrorKind::InvalidData)?;
                let floor = [
                    cutoff
                        .year()
                        .try_into()
                        .map_err(|_| io::ErrorKind::InvalidData)?,
                    cutoff.month(),
                    cutoff.day(),
                ];
                self.scan(&root, &root, &floor, &mut transcripts)?;
            }
            _ => return Err(io::ErrorKind::Unsupported.into()),
        }
        Ok(transcripts)
    }

    #[cfg(test)]
    fn latest(&self) -> io::Result<Option<RecentTranscript>> {
        Ok(RecentTranscript::latest_unowned(
            self.transcripts()?,
            &BTreeSet::new(),
        ))
    }

    fn scan(
        &self,
        root: &Path,
        folder: &Path,
        date_floor: &[u32],
        transcripts: &mut Vec<RecentTranscript>,
    ) -> io::Result<()> {
        if !real_directory(folder)? {
            return Ok(());
        }
        let Some(entries) = present(fs::read_dir(folder))? else {
            return Ok(());
        };
        for entry in entries {
            let Some(entry) = present(entry)? else {
                continue;
            };
            let Some(kind) = present(entry.file_type())? else {
                continue;
            };
            let path = entry.path();
            let name = entry.file_name();
            if let Some((&floor, rest)) = date_floor.split_first() {
                let width = if date_floor.len() == 3 { 4 } else { 2 };
                if kind.is_dir()
                    && let Some(part) = name.to_str().filter(|name| name.len() == width)
                    && let Ok(part) = part.parse::<u32>()
                    && part >= floor
                {
                    let child_floor = if part == floor {
                        rest
                    } else {
                        &[0, 0][..rest.len()]
                    };
                    self.scan(root, &path, child_floor, transcripts)?;
                }
                continue;
            }
            if !kind.is_file() || kind.is_symlink() {
                continue;
            }
            let Some(stem) = name.to_str().and_then(|name| name.strip_suffix(".jsonl")) else {
                continue;
            };
            let claude_id = match self.client {
                AccountClient::ClaudeCode if uuid::Uuid::parse_str(stem).is_ok() => Some(stem),
                AccountClient::Codex if stem.starts_with("rollout-") => None,
                _ => continue,
            };
            let Some(metadata) = present(entry.metadata())? else {
                continue;
            };
            let modified = metadata.modified()?;
            if DateTime::<Utc>::from(modified).timestamp_millis() < self.foreground.started_ms {
                continue;
            }
            let Some(file) = present(open_regular_nofollow(&path))? else {
                continue;
            };
            let Some((cwd, started_ms, id)) = read_session_header(file, claude_id) else {
                continue;
            };
            if uuid::Uuid::parse_str(&id).is_err()
                || (cwd != self.foreground.cwd
                    && fs::canonicalize(&cwd).ok().as_ref() != Some(&self.foreground.cwd))
            {
                continue;
            }
            transcripts.push(RecentTranscript {
                file: SessionFile {
                    root: root.to_owned(),
                    path,
                    id,
                },
                modified,
                started_ms,
            });
        }
        Ok(())
    }

    fn could_own(&self, source: &Self, transcript: &RecentTranscript) -> bool {
        self.client == source.client
            && self.home == source.home
            && self.foreground.cwd == source.foreground.cwd
            && self.foreground.started_ms
                <= DateTime::<Utc>::from(transcript.modified).timestamp_millis()
    }
}

#[derive(PartialEq, Eq)]
pub(in crate::pty) struct ObservedAgent {
    agent: PlainAgent,
    directory: ProfileScope,
    registration: Option<(String, ProfileDirectory)>,
}

impl Deref for ObservedAgent {
    type Target = PlainAgent;

    fn deref(&self) -> &Self::Target {
        &self.agent
    }
}

impl ObservedAgent {
    pub(in crate::pty) fn account(&self, store: &Store) -> Result<Option<String>, StoreError> {
        registered_account(
            store,
            self.client,
            &self.directory,
            self.registration.as_ref(),
        )
    }

    pub(in crate::pty) fn transcripts(&self) -> io::Result<Vec<RecentTranscript>> {
        self.require_current()?;
        let transcripts = self.agent.transcripts();
        self.require_current()?;
        transcripts
    }

    pub(in crate::pty) fn preferences(
        &self,
        transcript: &RecentTranscript,
    ) -> (Option<String>, Option<String>) {
        if self.require_current().is_err() {
            return (None, None);
        }
        let preferences = transcript.preferences(self.client);
        if self.require_current().is_ok() {
            preferences
        } else {
            (None, None)
        }
    }

    fn require_current(&self) -> io::Result<()> {
        self.directory
            .current_with(self.registration.as_ref().map(|(_, directory)| directory))
            .then_some(())
            .ok_or_else(|| io::ErrorKind::PermissionDenied.into())
    }
}

fn present<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        result => result.map(Some),
    }
}

fn real_directory(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !is_link(&meta) => Ok(true),
        Ok(_) => Err(io::ErrorKind::InvalidData.into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

pub(in crate::pty) struct RecentTranscript {
    pub file: SessionFile,
    modified: SystemTime,
    started_ms: i64,
}

impl RecentTranscript {
    pub(in crate::pty) fn latest_unowned(
        transcripts: Vec<Self>,
        owned: &BTreeSet<String>,
    ) -> Option<Self> {
        transcripts
            .into_iter()
            .filter(|transcript| !owned.contains(&transcript.file.id))
            .max_by(|left, right| left.order().cmp(&right.order()))
    }

    fn order(&self) -> (SystemTime, i64, &Path) {
        (self.modified, self.started_ms, &self.file.path)
    }

    pub(in crate::pty) fn preferences(
        &self,
        client: AccountClient,
    ) -> (Option<String>, Option<String>) {
        let mut facts = FileFacts::default();
        let _ = facts.refresh(&self.file, client);
        (facts.model, facts.effort)
    }
}

impl Manager {
    pub(in crate::pty) fn other_plain_session(
        &self,
        terminal: &str,
        default_home: &Path,
        source: &ObservedAgent,
        transcript: &RecentTranscript,
    ) -> bool {
        let sessions: Vec<_> = self
            .sessions
            .lock()
            .expect("PTY manager poisoned")
            .values()
            .filter(|session| session.id != terminal)
            .cloned()
            .collect();
        sessions.into_iter().any(|session| {
            session
                .running()
                .and_then(|process| {
                    process.hand_session.as_ref()?;
                    let foreground = process.control.foreground_session()?;
                    let client = match foreground.client {
                        ForegroundClient::ClaudeCode => AccountClient::ClaudeCode,
                        ForegroundClient::Codex => AccountClient::Codex,
                    };
                    let home = foreground.home.as_ref().map_or_else(
                        || default_home.join(client.plain_home()),
                        |path| foreground.cwd.join(path),
                    );
                    let home = fs::canonicalize(&home).unwrap_or(home);
                    Some(PlainAgent {
                        client,
                        home,
                        foreground,
                    })
                })
                .is_some_and(|agent| agent.could_own(source, transcript))
        })
    }
}

#[cfg(test)]
mod tests;
