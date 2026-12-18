//! Session facts for clients launched inside a plain PTY.

use std::{
    fs,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Mutex,
};

use ade_platform::{ForegroundClient, ForegroundSession, is_link, open_regular_nofollow};
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::{
    store::{AccountRecord, Store},
    supervisor::{Service, now},
    wire::{
        accounts::parse_limit_timestamp,
        agents::{AccountClient, DialogueUpdated},
        events::SubscriptionData,
        terminals::HandSession,
    },
};

use super::{Manager, Running, Session};

// Claude creates the transcript on first use. Ignore older sessions in the
// same cwd and leave new sessions outside this startup window unassociated.
const START_WINDOW_MS: i64 = 120_000;
const CLOCK_TOLERANCE_MS: i64 = 2_000;
const SEARCH_INTERVAL_MS: i64 = 5_000;
const POLL_INTERVAL_MS: i64 = 1_000;
const HEADER_BYTES: u64 = 128 * 1024;
const POLL_BYTES: u64 = 512 * 1024;
const MAX_LINE: usize = 8 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Observation {
    pub(super) client: AccountClient,
    home: PathBuf,
    pub(super) file: Option<SessionFile>,
    model: Option<String>,
    effort: Option<String>,
    size: Option<u64>,
}

impl Observation {
    pub(super) fn wire(&self, store: &Store) -> Result<HandSession, crate::store::StoreError> {
        Ok(HandSession {
            client: Some(self.client),
            model: self.model.clone(),
            effort: self.effort.clone(),
            account_id: account_for_home(self.client, &self.home, &store.accounts()?),
            transcript_path: self
                .file
                .as_ref()
                .and_then(|file| file.path.to_str())
                .map(str::to_owned),
            session_id: self
                .file
                .as_ref()
                .filter(|file| uuid::Uuid::parse_str(&file.id).is_ok())
                .map(|file| file.id.clone()),
        })
    }
}

/// Recheck the monitor's candidate against the actual foreground process.
pub(super) fn resume_candidate(
    store: &Store,
    process: &Running,
) -> Option<Result<(HandSession, PathBuf), crate::store::StoreError>> {
    let monitor = process.hand_session.as_ref()?;
    let foreground = process.control.foreground_session()?;
    let watch = monitor.watch.lock().expect("hand session watch poisoned");
    if watch.process.as_ref()? != &foreground {
        return None;
    }
    let observation = watch.current.as_ref()?;
    let file = observation.file.as_ref()?;
    if !file.readable()
        || find_session(
            observation.client,
            &observation.home,
            &foreground.cwd,
            foreground.started_ms,
        )
        .as_ref()?
            != file
    {
        return None;
    }
    Some(observation.wire(store).map(|facts| (facts, foreground.cwd)))
}

impl Manager {
    /// Two plain tabs can see the same transcript during overlapping startups.
    pub(super) fn other_plain_session(&self, terminal: &str, expected: &HandSession) -> bool {
        let sessions: Vec<_> = self
            .sessions
            .lock()
            .expect("PTY manager poisoned")
            .values()
            .filter(|session| session.id != terminal)
            .cloned()
            .collect();
        sessions.into_iter().any(|session| {
            let Some(process) = session.running() else {
                return false;
            };
            process.hand_session.as_ref().is_some_and(|monitor| {
                monitor
                    .current
                    .lock()
                    .expect("hand session snapshot poisoned")
                    .as_ref()
                    .is_some_and(|observation| {
                        Some(observation.client) == expected.client
                            && observation.file.as_ref().is_some_and(|file| {
                                expected.session_id.as_deref() == Some(file.id.as_str())
                            })
                    })
            })
        })
    }
}

fn account_for_home(
    client: AccountClient,
    home: &Path,
    accounts: &[AccountRecord],
) -> Option<String> {
    let mut matches = accounts
        .iter()
        .filter(|record| record.account.client == client && record.canonical.as_path() == home);
    let account = matches.next()?;
    matches.next().is_none().then(|| account.account.id.clone())
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct SessionFile {
    root: PathBuf,
    pub(super) path: PathBuf,
    pub(super) id: String,
}

impl SessionFile {
    pub(super) fn readable(&self) -> bool {
        let Some(parent) = self.path.parent() else {
            return false;
        };
        parent
            .ancestors()
            .take_while(|path| *path != self.root)
            .all(is_real_dir)
            && is_real_dir(&self.root)
            && fs::symlink_metadata(&self.path).is_ok_and(|meta| meta.is_file() && !is_link(&meta))
    }
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && !is_link(&meta))
}

#[derive(Default)]
pub(super) struct Monitor {
    watch: Mutex<Watch>,
    pub(super) current: Mutex<Option<Observation>>,
}

#[derive(Default)]
struct Watch {
    process: Option<ForegroundSession>,
    current: Option<Observation>,
    reader: FileFacts,
    search_at: i64,
    poll_at: i64,
}

impl Watch {
    fn refresh(&mut self, process: Option<ForegroundSession>, default_home: &Path, at: i64) {
        if self.process != process {
            self.process = process;
            self.current = None;
            self.reader = FileFacts::default();
            self.search_at = 0;
        }
        let Some(process) = &self.process else {
            return;
        };
        let client = match process.client {
            ForegroundClient::ClaudeCode => AccountClient::ClaudeCode,
            ForegroundClient::Codex => AccountClient::Codex,
        };
        let current = self.current.get_or_insert_with(|| {
            let home = process.home.as_ref().map_or_else(
                || default_home.join(client.plain_home()),
                |path| process.cwd.join(path),
            );
            Observation {
                client,
                home: fs::canonicalize(&home).unwrap_or(home),
                file: None,
                model: None,
                effort: None,
                size: None,
            }
        });
        // Recheck for a competing transcript while the start window is open.
        // Discover once even if the first observation comes after that window.
        let search_until = process.started_ms + START_WINDOW_MS + SEARCH_INTERVAL_MS;
        if self.search_at == 0 || (at >= self.search_at && self.search_at <= search_until) {
            self.search_at = at + SEARCH_INTERVAL_MS;
            let file = find_session(client, &current.home, &process.cwd, process.started_ms);
            if current.file != file {
                current.file = file;
                self.reader = FileFacts::default();
            }
        }
        current.size = current
            .file
            .as_ref()
            .and_then(|file| self.reader.refresh(file, client));
        if current.size.is_none() {
            current.file = None;
            self.reader = FileFacts::default();
        }
        current.model.clone_from(&self.reader.model);
        current.effort.clone_from(&self.reader.effort);
    }
}

pub(super) fn tick(service: &Service, store: &Mutex<Store>, session: &Session, process: &Running) {
    let Some(monitor) = &process.hand_session else {
        return;
    };
    let mut watch = monitor.watch.lock().expect("hand session watch poisoned");
    let at = now();
    if at < watch.poll_at {
        return;
    }
    watch.poll_at = at + POLL_INTERVAL_MS;
    watch.refresh(
        process.control.foreground_session(),
        service.platform.paths.home(),
        at,
    );
    let (changed, growth) = {
        let mut current = monitor
            .current
            .lock()
            .expect("hand session snapshot poisoned");
        let previous = current.as_ref();
        let next = watch.current.as_ref();
        let changed = match (previous, next) {
            (Some(previous), Some(next)) => {
                previous.client != next.client
                    || previous.home != next.home
                    || previous.file != next.file
                    || previous.model != next.model
                    || previous.effort != next.effort
            }
            _ => previous != next,
        };
        let size = next.and_then(|observation| observation.size);
        let growth = (size != previous.and_then(|observation| observation.size))
            .then_some(size)
            .flatten();
        current.clone_from(&watch.current);
        (changed, growth)
    };
    drop(watch);
    if changed || growth.is_some() {
        let store = store.lock().expect("store poisoned");
        if let Ok(Some(row)) = store.terminal(&session.id) {
            let project = row.project_id.clone();
            if changed {
                let _ = service.pty.publish_updated(service, &store, row);
            }
            if let Some(size) = growth {
                service.hub.publish(
                    SubscriptionData::TerminalDialogueUpdated(DialogueUpdated {
                        terminal_id: session.id.clone(),
                        generation: process.generation,
                        size,
                    }),
                    project,
                );
            }
        }
    }
}

fn find_session(
    client: AccountClient,
    home: &Path,
    cwd: &Path,
    started_ms: i64,
) -> Option<SessionFile> {
    let root = home.join(match client {
        AccountClient::ClaudeCode => "projects",
        AccountClient::Codex => "sessions",
        _ => return None,
    });
    if !is_real_dir(&root) {
        return None;
    }
    let mut folders = Vec::new();
    if client == AccountClient::ClaudeCode {
        let encoded: String = cwd
            .to_str()?
            .chars()
            .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
            .collect();
        folders.push(root.join(encoded));
    } else {
        // Codex stores rollouts under the start date in local time. Include
        // adjacent UTC dates for timezone differences and midnight launches.
        let date = DateTime::<Utc>::from_timestamp_millis(started_ms)?.date_naive();
        for date in [date.pred_opt()?, date, date.succ_opt()?] {
            folders.push(root.join(date.format("%Y/%m/%d").to_string()));
        }
    }
    let earliest = started_ms - CLOCK_TOLERANCE_MS;
    let latest = started_ms + START_WINDOW_MS;
    let mut found = None;
    for folder in folders {
        if !folder
            .ancestors()
            .take_while(|path| *path != root)
            .all(is_real_dir)
        {
            continue;
        }
        let mut entries = fs::read_dir(folder).ok()?;
        for entry in entries.by_ref().take(4096) {
            let entry = entry.ok()?;
            if !entry.file_type().ok()?.is_file() {
                continue;
            }
            let name = entry.file_name();
            let Some(stem) = name.to_str().and_then(|name| name.strip_suffix(".jsonl")) else {
                continue;
            };
            let named_session = match client {
                AccountClient::ClaudeCode if uuid::Uuid::parse_str(stem).is_ok() => Some(stem),
                AccountClient::Codex if stem.starts_with("rollout-") => None,
                _ => continue,
            };
            let path = entry.path();
            if let Ok(modified) = entry.metadata().ok()?.modified()
                && DateTime::<Utc>::from(modified).timestamp_millis() < earliest
            {
                continue;
            }
            let Some((record_cwd, start, id)) = session_header(&path, named_session) else {
                continue;
            };
            if !(earliest..=latest).contains(&start)
                || (record_cwd != cwd && fs::canonicalize(record_cwd).ok().as_deref() != Some(cwd))
            {
                continue;
            }
            if found.is_some() {
                return None;
            }
            found = Some(SessionFile {
                root: root.clone(),
                path,
                id,
            });
        }
        // An incomplete search cannot prove the candidate is unique.
        if entries.next().is_some() {
            return None;
        }
    }
    found
}

fn session_header(path: &Path, claude_id: Option<&str>) -> Option<(PathBuf, i64, String)> {
    let file = open_regular_nofollow(path).ok()?;
    let mut lines = BufReader::new(file.take(HEADER_BYTES)).split(b'\n');
    if claude_id.is_none() {
        let row: Value = serde_json::from_slice(&lines.next()?.ok()?).ok()?;
        if row["type"] != "session_meta" {
            return None;
        }
        let meta = &row["payload"];
        let start = meta["timestamp"]
            .as_str()
            .or_else(|| row["timestamp"].as_str())?;
        return Some((
            meta["cwd"].as_str()?.into(),
            parse_limit_timestamp(start)?,
            meta["id"].as_str()?.to_owned(),
        ));
    }
    for line in lines {
        let Ok(row) = serde_json::from_slice::<Value>(&line.ok()?) else {
            continue;
        };
        if matches!(row["type"].as_str(), Some("user" | "assistant"))
            && row["isSidechain"] != true
            && row["sessionId"].as_str() == claude_id
            && let Some(cwd) = row["cwd"].as_str()
            && let Some(start) = row["timestamp"].as_str().and_then(parse_limit_timestamp)
        {
            return Some((cwd.into(), start, claude_id?.to_owned()));
        }
    }
    None
}

#[derive(Default)]
struct FileFacts {
    offset: u64,
    line: Vec<u8>,
    skipping: bool,
    model: Option<String>,
    effort: Option<String>,
}

impl FileFacts {
    fn refresh(&mut self, session: &SessionFile, client: AccountClient) -> Option<u64> {
        if !session.readable() {
            return None;
        }
        let mut file = open_regular_nofollow(&session.path).ok()?;
        let size = file.metadata().ok()?.len();
        if size < self.offset {
            *self = Self::default();
        }
        if size == self.offset {
            return Some(size);
        }
        file.seek(SeekFrom::Start(self.offset)).ok()?;
        let mut reader = BufReader::new(file.take(POLL_BYTES.min(size - self.offset)));
        let mut part = Vec::new();
        loop {
            part.clear();
            let len = reader.read_until(b'\n', &mut part).ok()?;
            if len == 0 {
                break;
            }
            self.offset += len as u64;
            if !self.skipping {
                self.skipping = self.line.len() + len > MAX_LINE;
                if !self.skipping {
                    self.line.extend_from_slice(&part);
                }
            }
            if part.last() == Some(&b'\n') {
                if !self.skipping {
                    observe_facts(client, &self.line, &mut self.model, &mut self.effort);
                }
                self.line.clear();
                self.skipping = false;
            }
        }
        Some(size)
    }
}

fn observe_facts(
    client: AccountClient,
    line: &[u8],
    model: &mut Option<String>,
    effort: &mut Option<String>,
) {
    let Ok(row) = serde_json::from_slice::<Value>(line) else {
        return;
    };
    let text = |value: &Value| {
        value
            .as_str()
            .filter(|value| !value.trim().is_empty() && value.len() <= 200)
            .map(str::to_owned)
    };
    match (client, row["type"].as_str()) {
        (AccountClient::ClaudeCode, Some("assistant")) if row["isSidechain"] != true => {
            *model = text(&row["message"]["model"]).filter(|model| model != "<synthetic>");
        }
        (AccountClient::Codex, Some("turn_context")) => {
            *model = text(&row["payload"]["model"]);
            *effort = text(&row["payload"]["effort"]);
        }
        (AccountClient::Codex, Some("session_meta")) => {
            *model = text(&row["payload"]["model"]);
            *effort = text(&row["payload"]["reasoning_effort"]);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLAUDE: &str = include_str!("../../tests/fixtures/hand-session/claude.jsonl");
    const CODEX: &str = include_str!("../../tests/fixtures/hand-session/codex.jsonl");
    const CWD: &str = "/workspace/project";

    fn put(home: &Path, relative: &str, contents: &str) -> PathBuf {
        let path = home.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let file = fs::File::create(&path).unwrap();
        std::io::Write::write_all(&mut &file, contents.as_bytes()).unwrap();
        let modified = DateTime::<Utc>::from_timestamp_millis(start() + 10_000).unwrap();
        file.set_modified(modified.into()).unwrap();
        path
    }

    fn start() -> i64 {
        parse_limit_timestamp("2026-12-01T12:00:00.000Z").unwrap()
    }

    #[test]
    fn claude_uses_the_last_assistant_model_and_rejects_ambiguous_sessions() {
        let home = tempfile::tempdir().unwrap();
        let cwd = Path::new(CWD);
        let client = AccountClient::ClaudeCode;
        let path = put(
            home.path(),
            "projects/-workspace-project/00000000-0000-4000-8000-000000000001.jsonl",
            CLAUDE,
        );
        let session = find_session(client, home.path(), cwd, start()).unwrap();
        assert_eq!(session.path, path);
        let mut facts = FileFacts::default();
        assert_eq!(facts.refresh(&session, client), Some(CLAUDE.len() as u64));
        assert_eq!(facts.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(facts.effort, None);

        put(
            home.path(),
            "projects/-workspace-project/00000000-0000-4000-8000-000000000003.jsonl",
            &CLAUDE.replace(
                "00000000-0000-4000-8000-000000000001",
                "00000000-0000-4000-8000-000000000003",
            ),
        );
        assert!(find_session(client, home.path(), cwd, start()).is_none());
    }

    #[test]
    fn codex_uses_latest_turn_context_and_omits_absent_effort_after_growth() {
        let home = tempfile::tempdir().unwrap();
        let client = AccountClient::Codex;
        let cwd = Path::new(CWD);
        let path = put(
            home.path(),
            "sessions/2026/12/01/rollout-example.jsonl",
            CODEX,
        );
        assert!(
            find_session(client, home.path(), Path::new("/workspace/other"), start()).is_none()
        );
        assert!(find_session(client, home.path(), cwd, start() + 60_000).is_none());
        let session = find_session(client, home.path(), cwd, start()).unwrap();
        let mut facts = FileFacts::default();
        assert_eq!(facts.refresh(&session, client), Some(CODEX.len() as u64));
        assert_eq!(facts.model.as_deref(), Some("gpt-5.5"));
        assert_eq!(facts.effort.as_deref(), Some("xhigh"));

        use std::io::Write;
        let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
        let row = r#"{"type":"turn_context","payload":{"model":"gpt-5.4"}}"#;
        file.write_all(row.as_bytes()).unwrap();
        facts.refresh(&session, client).unwrap();
        assert_eq!(facts.model.as_deref(), Some("gpt-5.5"));
        file.write_all(b"\n").unwrap();
        facts.refresh(&session, client).unwrap();
        assert_eq!(facts.model.as_deref(), Some("gpt-5.4"));
        assert_eq!(facts.effort, None);
    }

    #[test]
    fn absent_facts_and_unknown_home_are_omitted() {
        let client = AccountClient::Codex;
        let facts = HandSession {
            client: Some(client),
            model: None,
            effort: None,
            account_id: account_for_home(client, Path::new("/workspace/unknown"), &[]),
            transcript_path: None,
            session_id: None,
        };
        assert_eq!(
            serde_json::to_value(facts).unwrap(),
            serde_json::json!({"client": "codex"})
        );
    }
}
