//! Session facts for clients launched inside a plain PTY.

use std::{
    fs,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use ade_platform::{ForegroundClient, ForegroundSession, Paths, is_link, open_regular_nofollow};
use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::{
    claude::{ProfileDirectory, ProfileScope},
    store::{AccountRecord, Store, StoreError},
    supervisor::{Service, now},
    wire::{
        accounts::{AccountBinding, parse_limit_timestamp},
        agents::{AccountClient, DialogueUpdated},
        events::SubscriptionData,
        terminals::HandSession,
    },
};

use super::{Running, Session};

pub(super) mod adoption;
#[cfg(test)]
pub(super) mod profile_tests;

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
    directory: ProfileScope,
    registration: Option<(String, ProfileDirectory)>,
    pub(super) file: Option<SessionFile>,
    model: Option<String>,
    effort: Option<String>,
    size: Option<u64>,
}

impl Observation {
    pub(super) fn wire(&self, store: &Store) -> Result<HandSession, StoreError> {
        let current = self.current();
        let file = current.then_some(self.file.as_ref()).flatten();
        Ok(HandSession {
            client: Some(self.client),
            model: self.model.clone().filter(|_| current),
            effort: self.effort.clone().filter(|_| current),
            account_id: self.account(store)?,
            transcript_path: file.and_then(|file| file.path.to_str()).map(str::to_owned),
            session_id: file
                .filter(|file| uuid::Uuid::parse_str(&file.id).is_ok())
                .map(|file| file.id.clone()),
        })
    }

    fn account(&self, store: &Store) -> Result<Option<String>, StoreError> {
        registered_account(
            store,
            self.client,
            &self.directory,
            self.registration.as_ref(),
        )
    }

    pub(super) fn current(&self) -> bool {
        self.directory
            .current_with(self.registration.as_ref().map(|(_, directory)| directory))
    }

    fn capture(
        process: &ForegroundSession,
        paths: Arc<dyn Paths>,
        accounts: &[AccountRecord],
        selected: &[AccountBinding],
    ) -> Self {
        let client = match process.client {
            ForegroundClient::ClaudeCode => AccountClient::ClaudeCode,
            ForegroundClient::Codex => AccountClient::Codex,
        };
        let path = process.home.as_ref().map_or_else(
            || paths.home().join(client.plain_home()),
            |path| process.cwd.join(path),
        );
        let observed = ProfileDirectory::capture(paths.as_ref(), &path);
        let home = observed
            .as_ref()
            .map_or_else(|| path.clone(), |dir| dir.canonical().into());
        let selected = selected.iter().find(|binding| binding.client == client);
        let overlaps: Vec<_> = accounts
            .iter()
            .filter(|row| row.account.client == client)
            .map(|row| (row, ProfileDirectory::registered(row)))
            .filter(|(row, dir)| {
                dir.matches(&path, observed.as_ref())
                    || observed.as_ref().is_some_and(|observed| {
                        paths
                            .canonicalize(Path::new(&row.account.home.path))
                            .is_ok_and(|canonical| canonical.as_path() == observed.canonical())
                    })
            })
            .collect();
        let intact = |dir: &ProfileDirectory| {
            observed
                .as_ref()
                .is_some_and(|home| dir.same_directory(home))
                && dir.current(paths.as_ref())
        };
        let mut eligible = overlaps.iter().filter(|(row, dir)| {
            !row.profile_retired
                && row.removed_at.is_none()
                // The applied binding precedes the shell. Without it, equal or
                // earlier process times cannot establish which registration ran.
                && selected.map_or(row.created_at < process.started_ms, |binding| {
                    binding.account_id == row.account.id
                })
                && intact(dir)
        });
        let registration = eligible
            .next()
            .filter(|_| eligible.next().is_none())
            .map(|(row, dir)| (row.account.id.clone(), dir.clone()));
        let plain = match overlaps.as_slice() {
            [] => true,
            [(row, dir)] => row.removed_at.is_some() && !row.profile_retired && intact(dir),
            _ => false,
        };
        let directory = match observed {
            Some(dir) if plain || registration.is_some() => ProfileScope::Bound(paths, dir),
            _ => ProfileScope::Unavailable,
        };
        Self {
            client,
            home,
            directory,
            registration,
            file: None,
            model: None,
            effort: None,
            size: None,
        }
    }
}

fn registered_account(
    store: &Store,
    client: AccountClient,
    directory: &ProfileScope,
    registration: Option<&(String, ProfileDirectory)>,
) -> Result<Option<String>, StoreError> {
    let Some((id, expected)) = registration else {
        return Ok(None);
    };
    Ok(store
        .account(id)?
        .filter(|row| {
            !row.profile_retired
                && row.account.client == client
                && ProfileDirectory::registered(row) == *expected
                && directory.current_with(Some(expected))
        })
        .map(|_| id.clone()))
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
    fn refresh(
        &mut self,
        process: Option<ForegroundSession>,
        observation: Option<Observation>,
        at: i64,
    ) {
        if self.process != process {
            self.process = process;
            self.current = observation;
            self.reader = FileFacts::default();
            self.search_at = 0;
        }
        let (Some(process), Some(current)) = (&self.process, &mut self.current) else {
            return;
        };
        if !current.current() {
            current.invalidate();
            self.reader = FileFacts::default();
            return;
        }
        let client = current.client;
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
        if !current.current() {
            current.invalidate();
            self.reader = FileFacts::default();
            return;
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
        if !current.current() {
            current.invalidate();
            self.reader = FileFacts::default();
        }
    }
}

impl Observation {
    fn invalidate(&mut self) {
        self.directory = ProfileScope::Unavailable;
        self.file = None;
        self.size = None;
        self.model = None;
        self.effort = None;
    }
}

pub(super) fn tick(service: &Service, store: &Mutex<Store>, session: &Session, process: &Running) {
    sample(service, store, session, process, false);
}

pub(in crate::pty) fn refresh_for_adoption(
    service: &Service,
    session: &Session,
    process: &Running,
) {
    if let Ok(_lifecycle) = session.lifecycle.try_lock()
        && session
            .running()
            .is_some_and(|current| current.generation == process.generation)
        && let Some(store) = service.store_handle()
    {
        sample(service, &store, session, process, true);
    }
}

fn sample(
    service: &Service,
    store: &Mutex<Store>,
    session: &Session,
    process: &Running,
    force: bool,
) {
    let Some(monitor) = &process.hand_session else {
        return;
    };
    let at = now();
    {
        let mut watch = monitor.watch.lock().expect("hand session watch poisoned");
        if !force && at < watch.poll_at {
            return;
        }
        watch.poll_at = at + POLL_INTERVAL_MS;
    }
    let foreground = process.control.foreground_session();
    let capture = monitor
        .watch
        .lock()
        .expect("hand session watch poisoned")
        .process
        != foreground;
    let observation = if let Some(foreground) = foreground.as_ref().filter(|_| capture) {
        let inputs = {
            let store = store.lock().expect("store poisoned");
            store
                .history_accounts()
                .and_then(|accounts| Ok((accounts, store.terminal_accounts(&session.id)?)))
        };
        let Ok((accounts, selected)) = inputs else {
            return;
        };
        Some(Observation::capture(
            foreground,
            service.platform.paths.clone(),
            &accounts,
            &selected,
        ))
    } else {
        None
    };
    let mut watch = monitor.watch.lock().expect("hand session watch poisoned");
    watch.refresh(foreground, observation, at);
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
                    || previous.directory != next.directory
                    || previous.registration != next.registration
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
        if let Ok(Some(row)) = store.terminal(&session.id)
            && row.generation == process.generation
        {
            let project = row.project_id.clone();
            if changed {
                let _ = service.pty.publish_updated(service, &store, row);
            }
            if let Some(size) = growth
                && monitor
                    .current
                    .lock()
                    .expect("hand session snapshot poisoned")
                    .clone()
                    .is_some_and(|observation| {
                        observation.current()
                            && observation.size == Some(size)
                            && (observation.registration.is_none()
                                || observation.account(&store).is_ok_and(|id| id.is_some()))
                    })
            {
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
    read_session_header(file, claude_id)
}

fn read_session_header(file: fs::File, claude_id: Option<&str>) -> Option<(PathBuf, i64, String)> {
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
        use ade_platform::fake;

        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(fake::FakeConfig::new(root.path())).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        let home = root.path().join("unknown");
        fs::create_dir(&home).unwrap();
        let foreground = ForegroundSession {
            client: ForegroundClient::Codex,
            pid: 12,
            started_ms: 1,
            cwd: root.path().into(),
            home: Some(home),
        };
        let facts = Observation::capture(
            &foreground,
            platform.paths.clone(),
            &store.history_accounts().unwrap(),
            &[],
        )
        .wire(&store)
        .unwrap();
        assert_eq!(
            serde_json::to_value(facts).unwrap(),
            serde_json::json!({"client": "codex"})
        );
    }
}
