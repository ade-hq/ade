use std::{
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Component, Path, PathBuf},
};

use serde_json::Value;
use uuid::Uuid;

use super::{Confirmation, Generation, StartSource};
use crate::wire::agents::{AccountClient, AdapterBoundBy, AdapterTokens, AdapterVerification};

const MAX_RECORD_BYTES: u64 = 8 * 1024 * 1024;
const BATCH_LINES: usize = 256;
const FIRST_TRANSCRIPT_GRACE_MS: i64 = 10_000;

#[derive(Debug)]
pub struct UsageRecord {
    pub id: String,
    pub model: String,
    pub hour: i64,
    pub at: i64,
    pub tokens: AdapterTokens,
}

/// What the core takes from one line of a transcript.
enum Row {
    Usage { record: UsageRecord, complete: bool },
    Compaction,
}

pub struct Transcript {
    pub path: PathBuf,
    pub session_id: String,
}

pub struct Batch {
    pub records: Vec<UsageRecord>,
    /// Indexes of Claude usage snapshots that have no completed message yet.
    /// The display keeps its existing record stream.
    pub(crate) unfinished: Vec<usize>,
    /// How many times Claude Code recorded a compaction here (control.md 7.4).
    pub compactions: u32,
    pub read_bytes: u64,
    pub unreadable: bool,
    pub more: bool,
}

// Only complete, individually bounded records can establish ownership or delivery.
// A long transcript can have its first derived-from row after all the copied turns.
fn ownership_rows(path: &Path) -> Option<impl Iterator<Item = Option<Value>>> {
    let file = File::open(path).ok()?;
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    Some(std::iter::from_fn(move || {
        line.clear();
        match reader
            .by_ref()
            .take(MAX_RECORD_BYTES + 1)
            .read_until(b'\n', &mut line)
        {
            Ok(0) => None,
            Ok(n) if n as u64 <= MAX_RECORD_BYTES && line.ends_with(b"\n") => {
                Some(serde_json::from_slice(&line).ok())
            }
            _ => Some(None),
        }
    }))
}

impl Generation {
    pub(crate) fn ownership_organization(&self) -> Option<Uuid> {
        let transcript = self.transcript().ok()??;
        let mut organization = None;
        for row in ownership_rows(&transcript.path)? {
            let row = row?;
            if row.get("type").and_then(Value::as_str) != Some("session-owner") {
                continue;
            }
            let current = Uuid::parse_str(row.get("organizationUuid")?.as_str()?).ok()?;
            if organization.is_some_and(|previous| previous != current) {
                return None;
            }
            organization = Some(current);
        }
        organization
    }

    /// Check a claimed ownership copy in the same transcript directory as the
    /// resumed conversation. A report by itself cannot change the binding.
    pub(crate) fn ownership_copy(
        &self,
        report: &crate::wire::agents::ReportArgs,
    ) -> Option<(PathBuf, Uuid)> {
        let original = self.transcript().ok()??;
        let previous = original.path.canonicalize().ok()?;
        let id = report.payload.get("session_id")?.as_str()?;
        if id == original.session_id || Uuid::parse_str(id).is_err() {
            return None;
        }
        let reported = super::transcript_path(report)?;
        let path = previous.with_file_name(format!("{id}.jsonl"));
        if !reported.is_absolute() || reported.canonicalize().ok()? != path || !path.is_file() {
            return None;
        }
        let organization = Self::copy_organization(&path, &original.session_id)?;
        Some((path, organization))
    }

    pub(crate) fn copy_organization(path: &Path, previous: &str) -> Option<Uuid> {
        let mut rows = ownership_rows(path)?;
        let owner = rows.next()??;
        if owner.get("type")?.as_str()? != "session-owner" {
            return None;
        }
        let organization = Uuid::parse_str(owner.get("organizationUuid")?.as_str()?).ok()?;
        for row in rows {
            let row = row?;
            if row.get("type").and_then(Value::as_str) != Some("derived-from")
                || row.get("v").and_then(Value::as_u64) != Some(1)
            {
                continue;
            }
            let Some(parents) = row.get("sessions").and_then(Value::as_object) else {
                continue;
            };
            if parents.values().any(|parent| {
                parent.get("type").and_then(Value::as_str) == Some("claude_code_session")
                    && parent.get("id").and_then(Value::as_str) == Some(previous)
                    && matches!(
                        parent.get("via").and_then(Value::as_str),
                        Some("branch" | "fork")
                    )
            }) {
                return Some(organization);
            }
        }
        None
    }

    pub(crate) fn copy_last_message_time(path: &Path) -> Option<String> {
        let mut file = File::open(path).ok()?;
        let start = file.metadata().ok()?.len().saturating_sub(MAX_RECORD_BYTES);
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut reader = BufReader::new(file.take(MAX_RECORD_BYTES));
        let mut line = String::new();
        if start != 0 {
            reader.read_line(&mut line).ok()?;
        }
        let mut last = None;
        loop {
            line.clear();
            if reader.read_line(&mut line).ok()? == 0 {
                break;
            }
            let row: Value = serde_json::from_str(&line).ok()?;
            if row["isSidechain"] == true
                || row["isMeta"] == true
                || !matches!(row["type"].as_str(), Some("user" | "assistant"))
            {
                continue;
            }
            let Some(time) = row["timestamp"]
                .as_str()
                .and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok())
            else {
                continue;
            };
            last = Some(last.map_or(time, |last| std::cmp::max(last, time)));
        }
        last.map(|time| time.to_rfc3339())
    }

    /// Copied rows carry forkedFrom. Only one new user row can acknowledge the
    /// message that reached the account question.
    pub(crate) fn ownership_message_delivered(path: &Path, prompt: &str) -> Option<bool> {
        let mut completed = 0;
        for row in ownership_rows(path)? {
            let row = row?;
            if row["type"] != "user"
                || row.get("forkedFrom").is_some()
                || row["message"]["role"] != "user"
            {
                continue;
            }
            let content = &row["message"]["content"];
            let text = content.as_str().or_else(|| {
                let [block] = content.as_array()?.as_slice() else {
                    return None;
                };
                (block["type"] == "text")
                    .then(|| block["text"].as_str())
                    .flatten()
            });
            if text == Some(prompt) {
                completed += 1;
                if completed > 1 {
                    return Some(false);
                }
            }
        }
        Some(completed == 1)
    }

    /// Whether the Resume preflight, which looks under the generation's home, finds this file.
    /// A Qwen session the CLI keeps elsewhere (a runtime directory ADE cannot see, adapters.md
    /// 4.4) is still read for usage, but is not marked resumable.
    pub fn resumes_from(&self, transcript: &Transcript) -> bool {
        let folder = match self.binding.client {
            AccountClient::Antigravity => "brain",
            AccountClient::Codex => "sessions",
            _ => "projects",
        };
        transcript.path.starts_with(self.home.join(folder))
    }

    /// Claude's startup hook can verify a new session before it writes its first message.
    pub(crate) fn awaiting_first_transcript(&self, now: i64) -> bool {
        self.binding.client == AccountClient::ClaudeCode
            && self.binding.session.bound_by == Some(AdapterBoundBy::Launch)
            && !self.binding.session.resumable
            && self.usage_ends.is_empty()
            && self
                .first_prompt_submit
                .or(self.last_prompt_submit)
                .map_or(!self.prompt_passed, |at| {
                    now.saturating_sub(at) < FIRST_TRANSCRIPT_GRACE_MS
                })
            && matches!(
                &self.confirmation,
                Some(Confirmation::Confirmed(evidence))
                    if evidence.source == StartSource::Startup
                        && evidence.transcript_path.is_some()
                        && self.binding.session.id.as_ref() == Some(&evidence.session_id)
            )
    }

    pub fn transcript(&self) -> io::Result<Option<Transcript>> {
        self.profile.require_current()?;
        let transcript = self.find_transcript();
        self.profile.require_current()?;
        transcript
    }

    fn find_transcript(&self) -> io::Result<Option<Transcript>> {
        let session = &self.binding.session;
        if session.verification != AdapterVerification::Verified {
            return Ok(None);
        }
        let Some(id) = &session.id else {
            return Ok(None);
        };
        if self.binding.client == AccountClient::Codex {
            return Transcript::find_for(AccountClient::Codex, &self.home, id);
        }
        if self.binding.client == AccountClient::Antigravity {
            return self.antigravity_transcript(id);
        }
        let reported = match (&session.bound_by, &self.confirmation) {
            (Some(AdapterBoundBy::Transition), _) => self.clear_transcript_path.as_deref(),
            (_, Some(Confirmation::Confirmed(evidence))) if evidence.session_id == *id => {
                evidence.transcript_path.as_deref()
            }
            _ => None,
        };
        let Some(reported) = reported else {
            return Ok(None);
        };
        if !reported.is_absolute() {
            return Err(invalid_transcript_path());
        }
        let nested = (self.binding.client == AccountClient::QwenCode).then_some("chats");
        // Qwen Code reports the session path it uses, wherever its settings put the runtime
        // directory; the reported path counts when it has the layout of a session file.
        let root = reported_root(self.binding.client, reported, id).unwrap_or(self.home.clone());
        let configured = root.join("projects");
        let projects = match configured.canonicalize() {
            Ok(path) => path,
            Err(error) if error.kind() == io::ErrorKind::NotFound => configured.clone(),
            Err(error) => return Err(error),
        };
        let name = format!("{id}.jsonl");
        let path = match reported.canonicalize() {
            Ok(path) => path,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if session_relative(reported, &projects, nested, &name).is_some()
                    || session_relative(reported, &configured, nested, &name).is_some()
                {
                    return Ok(None);
                }
                return Err(invalid_transcript_path());
            }
            Err(error) => return Err(error),
        };
        let relative = session_relative(&path, &projects, nested, &name)
            .ok_or_else(invalid_transcript_path)?;
        if !path.is_file() {
            return Err(invalid_transcript_path());
        }
        // Keep the key identical to the one used by the pre-spawn resume boundary.
        Ok(Some(Transcript {
            path: configured.join(relative),
            session_id: id.clone(),
        }))
    }
}

impl Generation {
    /// Antigravity CLI keeps `<dir>/brain/<id>/.system_generated/logs/transcript.jsonl`.
    /// `<dir>` is the CLI's folder in the OS user's home, or the one the hook-reported
    /// `transcriptPath` has the layout of (adapters.md 5.1).
    fn antigravity_transcript(&self, id: &str) -> io::Result<Option<Transcript>> {
        let reported = match &self.confirmation {
            Some(Confirmation::Confirmed(evidence)) if evidence.session_id == id => {
                evidence.transcript_path.as_deref()
            }
            _ => None,
        };
        let root = match reported {
            Some(path) if !path.is_absolute() => return Err(invalid_transcript_path()),
            Some(path) => crate::agents::antigravity::reported_root(path, id)
                .ok_or_else(invalid_transcript_path)?,
            None => self.home.clone(),
        };
        let path = crate::agents::antigravity::transcript_path(&root, id);
        if !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
            return Ok(None);
        }
        Ok(Some(Transcript {
            path,
            session_id: id.into(),
        }))
    }
}

/// `<root>` of `<root>/projects/<project>/chats/<id>.jsonl`, the layout of a Qwen Code session
/// file, for a path that has it.
fn reported_root(client: AccountClient, reported: &Path, id: &str) -> Option<PathBuf> {
    if client != AccountClient::QwenCode || reported.file_name()? != format!("{id}.jsonl").as_str()
    {
        return None;
    }
    let chats = reported
        .parent()
        .filter(|path| path.file_name() == Some("chats".as_ref()))?;
    let projects = chats
        .parent()?
        .parent()
        .filter(|path| path.file_name() == Some("projects".as_ref()))?;
    projects.parent().map(Path::to_path_buf)
}

/// `<project>/<name>`, or `<project>/<nested>/<name>` for an agent CLI that keeps a folder between.
fn session_relative<'a>(
    path: &'a Path,
    projects: &Path,
    nested: Option<&str>,
    name: &str,
) -> Option<&'a Path> {
    let relative = path.strip_prefix(projects).ok()?;
    let mut parts = relative.components();
    if matches!(parts.next(), Some(Component::Normal(_)))
        && nested.is_none_or(
            |folder| matches!(parts.next(), Some(Component::Normal(part)) if part == folder),
        )
        && matches!(parts.next(), Some(Component::Normal(file)) if file == name)
        && parts.next().is_none()
    {
        Some(relative)
    } else {
        None
    }
}

fn invalid_transcript_path() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Claude transcript path does not match the session under the selected home",
    )
}

impl Transcript {
    /// The session id of a conversation file: its stem, except for Antigravity, whose files all
    /// have one name and sit in a folder named by the conversation.
    pub(crate) fn session_id_of(client: AccountClient, path: &Path) -> Option<&str> {
        if client == AccountClient::Antigravity {
            return crate::agents::antigravity::conversation_of(path);
        }
        path.file_stem()?.to_str()
    }

    pub(crate) fn session_path(path: &Path) -> Option<PathBuf> {
        let parent = path.parent()?;
        if parent.file_name()? == "subagents"
            && let Some(session_dir) = parent.parent()
            && let Some(id) = session_dir.file_name().and_then(|name| name.to_str())
            && Uuid::parse_str(id).is_ok()
        {
            let mut name = session_dir.file_name()?.to_os_string();
            name.push(".jsonl");
            Some(session_dir.with_file_name(name))
        } else {
            Some(path.into())
        }
    }

    pub(crate) fn subagents(&self, client: AccountClient) -> io::Result<Vec<Self>> {
        if client == AccountClient::Codex {
            return Ok(Vec::new());
        }
        let dir = self.path.with_extension("").join("subagents");
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut transcripts = Vec::new();
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|extension| extension == "jsonl")
                && entry.file_type()?.is_file()
            {
                transcripts.push(Self {
                    path,
                    session_id: self.session_id.clone(),
                });
            }
        }
        Ok(transcripts)
    }

    /// Session ids can be found in any project in this home. A duplicate is ambiguous.
    pub fn find(home: &Path, id: &str) -> io::Result<Option<Self>> {
        Self::find_for(AccountClient::ClaudeCode, home, id)
    }

    /// `find` for the layout of one agent CLI: Qwen Code keeps `<project>/chats/<id>.jsonl`.
    pub fn find_for(client: AccountClient, home: &Path, id: &str) -> io::Result<Option<Self>> {
        if Uuid::parse_str(id).is_err() {
            return Ok(None);
        }
        if client == AccountClient::Codex {
            return Ok(
                crate::dialogue::codex::find(&home.join("sessions"), id)?.map(|path| Self {
                    path,
                    session_id: id.into(),
                }),
            );
        }
        if client == AccountClient::Antigravity {
            let path = crate::agents::antigravity::transcript_path(home, id);
            return Ok(fs::symlink_metadata(&path)
                .is_ok_and(|meta| meta.is_file())
                .then(|| Self {
                    path,
                    session_id: id.into(),
                }));
        }
        let folder = (client == AccountClient::QwenCode).then_some("chats");
        let paths = match fs::read_dir(home.join("projects")) {
            Ok(paths) => paths,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let name = format!("{id}.jsonl");
        let mut found = None;
        for project in paths {
            let project = project?;
            if !project.file_type()?.is_dir() {
                continue;
            }
            let mut path = project.path();
            path.extend(folder);
            path.push(&name);
            if fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
                if found.is_some() {
                    return Err(io::Error::other(
                        "multiple transcripts for the same Claude session",
                    ));
                }
                found = Some(Self {
                    path,
                    session_id: id.into(),
                });
            }
        }
        Ok(found)
    }

    pub fn batch(
        &self,
        start: u64,
        end: Option<u64>,
        model: Option<&str>,
        at: i64,
    ) -> io::Result<Batch> {
        self.batch_with(start, end, |line| decode(line, model, at))
    }

    /// `batch` for the file format of the generation's agent CLI.
    pub fn batch_for(
        &self,
        client: AccountClient,
        start: u64,
        end: Option<u64>,
        model: Option<&str>,
        at: i64,
    ) -> io::Result<Batch> {
        self.batch_with(start, end, |line| {
            let record = match client {
                AccountClient::ClaudeCode => return decode(line, model, at),
                AccountClient::Codex => {
                    crate::agents::codex::usage::decode(line, &self.session_id, model, at)
                }
                AccountClient::QwenCode => crate::agents::qwen::decode(line, model, at),
                AccountClient::Antigravity => crate::agents::antigravity::decode(line, model, at),
                AccountClient::OpenCode2 => Ok(None),
            }?;
            Ok(record.map(|record| Row::Usage {
                record,
                complete: true,
            }))
        })
    }

    fn batch_with(
        &self,
        start: u64,
        end: Option<u64>,
        decode: impl Fn(&[u8]) -> Result<Option<Row>, ()>,
    ) -> io::Result<Batch> {
        let mut file = File::open(&self.path)?;
        let end = end.unwrap_or(file.metadata()?.len());
        if start > end {
            return Err(io::Error::other("Claude transcript was shortened"));
        }
        file.seek(SeekFrom::Start(start))?;
        let mut reader = BufReader::new(file.take(end - start));
        let mut batch = Batch {
            records: Vec::new(),
            unfinished: Vec::new(),
            compactions: 0,
            read_bytes: start,
            unreadable: false,
            more: false,
        };
        let mut line = Vec::new();
        for _ in 0..BATCH_LINES {
            line.clear();
            let read = (&mut reader)
                .take(MAX_RECORD_BYTES + 1)
                .read_until(b'\n', &mut line)?;
            if read as u64 > MAX_RECORD_BYTES {
                batch.unreadable = true;
                return Ok(batch);
            }
            if line.last() != Some(&b'\n') {
                return Ok(batch);
            }
            match decode(&line) {
                Ok(Some(Row::Usage { record, complete })) => {
                    if !complete {
                        batch.unfinished.push(batch.records.len());
                    }
                    batch.records.push(record);
                }
                Ok(Some(Row::Compaction)) => batch.compactions += 1,
                Ok(None) => {}
                Err(()) => {
                    batch.unreadable = true;
                    return Ok(batch);
                }
            }
            batch.read_bytes += read as u64;
        }
        batch.more = batch.read_bytes < end;
        Ok(batch)
    }
}

fn decode(line: &[u8], launch_model: Option<&str>, at: i64) -> Result<Option<Row>, ()> {
    if line.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    let row: Value = serde_json::from_slice(line).map_err(|_| ())?;
    if !row.is_object() {
        return Err(());
    }
    if row.get("forkedFrom").is_some() {
        return Ok(None);
    }
    if row["type"] == "system" && row["subtype"] == "compact_boundary" {
        return Ok(Some(Row::Compaction));
    }
    if row["type"] != "assistant" {
        return Ok(None);
    }
    let message = &row["message"];
    let model = message["model"]
        .as_str()
        .or(launch_model)
        .unwrap_or_default();
    if model == "<synthetic>" {
        return Ok(None);
    }
    let usage = &message["usage"];
    let required = |key| usage[key].as_u64().ok_or(());
    let optional = |key| {
        usage
            .get(key)
            .map_or(Ok(0), |value: &Value| value.as_u64().ok_or(()))
    };
    let tokens = AdapterTokens {
        input_tokens: required("input_tokens")?,
        cache_read_tokens: optional("cache_read_input_tokens")?,
        cache_write_tokens: optional("cache_creation_input_tokens")?,
        output_tokens: required("output_tokens")?,
        reasoning_tokens: None,
    };
    let millis = row["timestamp"]
        .as_str()
        .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
        .map_or(at, |date| date.timestamp_millis());
    Ok(Some(Row::Usage {
        record: UsageRecord {
            id: message["id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or(())?
                .into(),
            model: model.into(),
            hour: millis.div_euclid(3_600_000) * 3_600_000,
            at: millis,
            tokens,
        },
        complete: message["stop_reason"]
            .as_str()
            .is_some_and(|reason| !reason.is_empty()),
    }))
}

#[cfg(test)]
mod spending_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_batch_preserves_the_order_of_finished_and_unfinished_snapshots() {
        let files = tempfile::tempdir().unwrap();
        let path = files.path().join("transcript.jsonl");
        let rows = [
            ("first", None, 25),
            ("later", Some("tool_use"), 60),
            ("third", None, 10),
            ("third", Some("end_turn"), 100),
        ]
        .map(|(id, stop_reason, output_tokens)| {
            json!({
                "type": "assistant",
                "message": {
                    "id": id,
                    "model": "fixture",
                    "stop_reason": stop_reason,
                    "usage": {"input_tokens": 3, "output_tokens": output_tokens},
                }
            })
        });
        let transcript_text = rows
            .into_iter()
            .map(|row| format!("{row}\n"))
            .collect::<String>();
        fs::write(&path, &transcript_text).unwrap();
        let transcript = Transcript {
            path,
            session_id: "session".into(),
        };
        let batch = transcript.batch(0, None, None, 0).unwrap();

        assert!(!batch.unreadable);
        assert_eq!(batch.read_bytes, transcript_text.len() as u64);
        assert_eq!(batch.unfinished, [0, 2]);
        let response_counts = batch
            .records
            .iter()
            .map(|record| (record.id.as_str(), record.tokens.output_tokens))
            .collect::<Vec<_>>();
        assert_eq!(
            response_counts,
            [("first", 25), ("later", 60), ("third", 10), ("third", 100)]
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_long_copy_keeps_its_owner_and_its_new_message() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("long.jsonl");
        let org = Uuid::now_v7();
        let previous = Uuid::now_v7().to_string();
        let mut file = File::create(&path).unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"session-owner","organizationUuid":org})
        )
        .unwrap();
        let history =
            json!({"type":"user","forkedFrom":{"sessionId":previous},"text":"x".repeat(30000)})
                .to_string();
        for _ in 0..300 {
            writeln!(file, "{history}").unwrap();
        }
        assert!(file.metadata().unwrap().len() > MAX_RECORD_BYTES);
        writeln!(
            file,
            "{}",
            json!({"type":"derived-from","v":1,"sessions":{"0":{
            "type":"claude_code_session","id":previous,"via":"branch"}}})
        )
        .unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"user","message":{"role":"user","content":"Continue"}})
        )
        .unwrap();
        drop(file);
        assert_eq!(Generation::copy_organization(&path, &previous), Some(org));
        assert_eq!(
            Generation::ownership_message_delivered(&path, "Continue"),
            Some(true)
        );
        fs::write(&path, vec![b'x'; MAX_RECORD_BYTES as usize + 1]).unwrap();
        assert_eq!(
            Generation::ownership_message_delivered(&path, "Continue"),
            None
        );
    }

    #[test]
    fn only_new_turns_on_the_copy_count_for_usage_and_compaction() {
        let mut answer = json!({"type":"assistant","message":{"id":"new","model":"opus","usage":{"input_tokens":7,"output_tokens":9}}});
        let mut boundary = json!({"type":"system","subtype":"compact_boundary"});
        let read = |value: &Value| decode(value.to_string().as_bytes(), None, 0).unwrap();
        assert!(matches!(read(&answer), Some(Row::Usage { .. })));
        assert!(matches!(read(&boundary), Some(Row::Compaction)));
        for row in [&mut answer, &mut boundary] {
            row["forkedFrom"] = json!({"sessionId":"previous"});
            assert!(read(row).is_none());
        }
    }

    #[test]
    fn a_copy_receipt_needs_exactly_one_new_user_message() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("copy.jsonl");
        let message = "Please check the punctuation in the draft.";
        let row = json!({"type":"user", "message":{"role":"user","content":message}});
        let mut fork = row.clone();
        fork["forkedFrom"] = json!({"sessionId":"a-fixture-parent"});
        for (rows, delivered) in [
            (format!("{fork}\n"), false),
            (format!("{fork}\n{row}\n"), true),
            (format!("{fork}\n{row}\n{row}\n"), false),
        ] {
            fs::write(&path, rows).unwrap();
            assert_eq!(
                Generation::ownership_message_delivered(&path, message),
                Some(delivered)
            );
        }
    }
}
