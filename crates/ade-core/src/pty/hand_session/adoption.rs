//! On-demand transcript selection for adopting a live plain terminal.

use std::{io, time::SystemTime};

use super::*;
use crate::pty::Manager;

#[derive(PartialEq, Eq)]
pub(in crate::pty) struct PlainAgent {
    pub client: AccountClient,
    pub home: PathBuf,
    pub foreground: ForegroundSession,
}

impl PlainAgent {
    pub(in crate::pty) fn read(process: &Running, default_home: &Path) -> Option<Self> {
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
        Some(Self {
            client,
            home,
            foreground,
        })
    }

    pub(in crate::pty) fn account(
        &self,
        store: &Store,
    ) -> Result<Option<String>, crate::store::StoreError> {
        Ok(account_for_home(
            self.client,
            &self.home,
            &store.accounts()?,
        ))
    }

    pub(in crate::pty) fn latest(&self) -> io::Result<Option<RecentTranscript>> {
        let cwd = &self.foreground.cwd;
        let (root, folder, depth) = match self.client {
            AccountClient::ClaudeCode => {
                let root = self.home.join("projects");
                let encoded = cwd
                    .to_str()
                    .ok_or(io::ErrorKind::InvalidData)?
                    .chars()
                    .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
                    .collect::<String>();
                let folder = root.join(encoded);
                (root, folder, 0)
            }
            AccountClient::Codex => {
                let root = self.home.join("sessions");
                (root.clone(), root, 3)
            }
            _ => return Err(io::ErrorKind::Unsupported.into()),
        };
        let mut newest = None;
        if real_directory(&root)? {
            self.scan(&root, &folder, depth, &mut newest)?;
        }
        Ok(newest)
    }

    fn scan(
        &self,
        root: &Path,
        folder: &Path,
        depth: u8,
        newest: &mut Option<RecentTranscript>,
    ) -> io::Result<()> {
        if !real_directory(folder)? {
            return Ok(());
        }
        for entry in fs::read_dir(folder)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let path = entry.path();
            if depth > 0 {
                if kind.is_dir() && !kind.is_symlink() {
                    self.scan(root, &path, depth - 1, newest)?;
                }
                continue;
            }
            if !kind.is_file() || kind.is_symlink() {
                continue;
            }
            let name = entry.file_name();
            let Some(stem) = name.to_str().and_then(|name| name.strip_suffix(".jsonl")) else {
                continue;
            };
            let claude_id = match self.client {
                AccountClient::ClaudeCode if uuid::Uuid::parse_str(stem).is_ok() => Some(stem),
                AccountClient::Codex if stem.starts_with("rollout-") => None,
                _ => continue,
            };
            let modified = entry.metadata()?.modified()?;
            if DateTime::<Utc>::from(modified).timestamp_millis() < self.foreground.started_ms
                || newest
                    .as_ref()
                    .is_some_and(|latest| modified < latest.modified)
            {
                continue;
            }
            let Some((cwd, started_ms, id)) =
                read_session_header(open_regular_nofollow(&path)?, claude_id)
            else {
                continue;
            };
            if uuid::Uuid::parse_str(&id).is_err()
                || (cwd != self.foreground.cwd
                    && fs::canonicalize(&cwd).ok().as_ref() != Some(&self.foreground.cwd))
            {
                continue;
            }
            let transcript = RecentTranscript {
                file: SessionFile {
                    root: root.to_owned(),
                    path,
                    id,
                },
                modified,
                started_ms,
            };
            if newest
                .as_ref()
                .is_none_or(|current| transcript.order() > current.order())
            {
                *newest = Some(transcript);
            }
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
        home: &Path,
        source: &PlainAgent,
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
                .and_then(|process| PlainAgent::read(&process, home))
                .is_some_and(|agent| agent.could_own(source, transcript))
        })
    }
}

#[cfg(test)]
mod tests;
