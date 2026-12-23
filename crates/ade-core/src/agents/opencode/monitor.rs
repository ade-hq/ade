//! Reconcile the volatile event feed with the owned server's session history.

use std::{
    collections::BTreeMap,
    io,
    path::Path,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use serde_json::Value;

use crate::{
    agents::{
        claude::{Generation, UsageRecord},
        turn_end::{Named, TurnOutcome},
    },
    supervisor::{now, timestamp},
    wire::agents::{AdapterBoundBy, AdapterNote, AdapterState, AdapterTokens, AdapterVerification},
};

use super::{
    choice::Model,
    server::{Attached, Endpoint},
};

const MAX_EVENT_BYTES: usize = 256 * 1024;
const MAX_MESSAGE_PAGES: usize = 40;
const MAX_RECORDS: usize = 2_000;
const RECONCILE_EVERY: Duration = Duration::from_secs(4);
const CONNECT_BOUND: Duration = Duration::from_secs(8);
const DRAIN_BOUND: Duration = Duration::from_secs(3);
/// How long a client with `--auto` may take to answer a request before it counts as left open.
const AUTO_REPLY: Duration = Duration::from_secs(3);

#[derive(Clone, Copy)]
enum Turn {
    Started,
    Succeeded,
    Failed,
    Interrupted,
}

#[derive(Default)]
struct Snapshot {
    state: Option<AdapterState>,
    confirmed: bool,
    /// The end of a turn as its event told it, until a look finds nothing left open.
    heard: Option<(Turn, i64)>,
    finished: Option<(Turn, i64)>,
    incomplete: bool,
    records: BTreeMap<String, UsageRecord>,
    steps: BTreeMap<String, AdapterTokens>,
    auto: bool,
    /// Requests an `--auto` client has yet to answer, and when each was first read.
    asked: BTreeMap<String, Instant>,
    /// The session's model as the server last named it.
    model: Option<Model>,
    /// OpenCode did not say that it has the person's first message.
    unsent: bool,
}

impl Snapshot {
    /// Whether something stays open until the person answers it. A form always does. `--auto`
    /// answers a permission request within moments, except one an organization policy marks.
    fn waits_for_person(&mut self, permissions: &[Value], forms: &[Value], at: Instant) -> bool {
        let mut waits = !forms.is_empty();
        let mut asked = BTreeMap::new();
        for request in permissions {
            let id = request["id"].as_str().unwrap_or_default();
            let since = self.asked.get(id).copied().unwrap_or(at);
            waits |= !self.auto
                || request["metadata"]["required"] == true
                || at.duration_since(since) >= AUTO_REPLY;
            asked.insert(id.to_owned(), since);
        }
        self.asked = asked;
        waits
    }
}

pub(crate) struct Monitor {
    pub session: String,
    snapshot: Arc<Mutex<Snapshot>>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    drain: tokio::sync::mpsc::UnboundedSender<mpsc::SyncSender<()>>,
    first: tokio::sync::mpsc::UnboundedSender<String>,
    pub endpoint: Endpoint,
}

impl Drop for Monitor {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }
}

impl Monitor {
    pub(crate) fn start(attached: Attached) -> io::Result<Self> {
        let Attached {
            endpoint,
            session,
            model,
            auto,
        } = attached;
        let snapshot = Arc::new(Mutex::new(Snapshot {
            auto,
            model: Some(model),
            ..Snapshot::default()
        }));
        let (ready, startup) = mpsc::sync_channel(1);
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let (drain, drainage) = tokio::sync::mpsc::unbounded_channel();
        let (first, message) = tokio::sync::mpsc::unbounded_channel();
        let endpoint_task = endpoint.clone();
        let session_task = session.clone();
        let snapshot_task = Arc::clone(&snapshot);
        let started_at = now();
        let monitor = Self {
            session,
            snapshot,
            stop: Some(stop),
            drain,
            first,
            endpoint,
        };
        std::thread::Builder::new()
            .name("opencode-server-events".into())
            .spawn(move || {
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                runtime.block_on(async move {
                    let sending =
                        send_first(&endpoint_task, &session_task, &snapshot_task, message);
                    let following = follow(
                        endpoint_task.clone(),
                        session_task.clone(),
                        Arc::clone(&snapshot_task),
                        started_at,
                        ready,
                        drainage,
                    );
                    tokio::select! {
                        _ = stopped => {}
                        _ = async { tokio::join!(sending, following) } => {}
                    }
                });
            })?;
        startup
            .recv_timeout(CONNECT_BOUND)
            .map_err(|_| io::Error::other("OpenCode 2 event subscription was not ready"))?;
        Ok(monitor)
    }

    /// Send the person's first message, once the client runs that answers for it and shows it.
    pub(crate) fn send_first(&self, message: String) {
        let _ = self.first.send(message);
    }

    pub(crate) fn reconcile_at_exit(&self) {
        if self.stop.is_none() {
            return;
        }
        let (result, receive) = mpsc::sync_channel(1);
        if self.drain.send(result).is_err() || receive.recv_timeout(DRAIN_BOUND).is_err() {
            self.snapshot
                .lock()
                .expect("OpenCode reports poisoned")
                .incomplete = true;
        }
    }

    /// Stop reading before the server is told to end: what its end does to the stream says nothing
    /// about the session. What was read so far stays to be applied.
    pub(crate) fn detach(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
            let read =
                std::mem::take(&mut *self.snapshot.lock().expect("OpenCode reports poisoned"));
            self.snapshot = Arc::new(Mutex::new(read));
        }
    }

    pub(crate) fn apply(
        &self,
        generation: &mut Generation,
        write: impl FnMut(&[UsageRecord]) -> Result<(), crate::store::StoreError>,
    ) -> Result<(), crate::store::StoreError> {
        self.snapshot
            .lock()
            .expect("OpenCode reports poisoned")
            .apply(&self.session, generation, write)
    }
}

/// What the monitor records of a new launch once the server showed its session.
#[cfg(test)]
pub(crate) fn confirm(session: &str, generation: &mut Generation) {
    let mut snapshot = Snapshot {
        confirmed: true,
        ..Snapshot::default()
    };
    snapshot.apply(session, generation, |_| Ok(())).unwrap();
}

impl Snapshot {
    fn apply(
        &mut self,
        session: &str,
        generation: &mut Generation,
        mut write: impl FnMut(&[UsageRecord]) -> Result<(), crate::store::StoreError>,
    ) -> Result<(), crate::store::StoreError> {
        let snapshot = self;
        if !snapshot.records.is_empty() {
            let records = std::mem::take(&mut snapshot.records);
            let batch: Vec<_> = records.into_values().collect();
            if let Err(error) = write(&batch) {
                snapshot
                    .records
                    .extend(batch.into_iter().map(|record| (record.id.clone(), record)));
                return Err(error);
            }
        }
        if snapshot.confirmed
            && generation.binding.session.verification == AdapterVerification::Pending
        {
            // The generation holds the session from here until its end is proved.
            let binding = &mut generation.binding.session;
            binding.id = Some(session.to_owned());
            binding.bound_by = Some(AdapterBoundBy::Launch);
            binding.verification = AdapterVerification::Verified;
            binding.resumable = true;
            binding.bound_at = Some(Some(timestamp(now())));
        }
        if let Some(state) = snapshot
            .state
            .filter(|state| *state != generation.binding.state)
        {
            generation.binding.state = state;
            generation.binding.state_since = timestamp(now());
            if matches!(state, AdapterState::Running | AdapterState::WaitingApproval) {
                generation.turn.began();
            }
            if state != AdapterState::WaitingInput {
                generation.binding.idle_confirmed_at = None;
            }
        }
        if let Some((turn, at)) = snapshot.finished.take() {
            generation.last_stop = Some(at);
            generation.binding.idle_confirmed_at = Some(timestamp(at));
            let outcome = match turn {
                Turn::Failed => TurnOutcome::Failed,
                Turn::Interrupted => TurnOutcome::Interrupted,
                _ => TurnOutcome::Done,
            };
            // It says nothing about background work.
            generation.turn.ended(at, outcome, None, Named::default());
            generation.binding.last_error = match turn {
                Turn::Failed => Some("OpenCode execution failed".into()),
                Turn::Interrupted => Some("OpenCode execution interrupted".into()),
                _ => None,
            };
        }
        if std::mem::take(&mut snapshot.unsent) {
            generation.binding.last_error =
                Some("OpenCode did not confirm the first message".into());
        }
        if let Some(model) = &snapshot.model {
            if generation
                .session_model
                .as_ref()
                .is_some_and(|had| had.name != model.name)
            {
                generation.model_before = None;
            }
            generation.session_model = Some(model.clone());
        }
        generation.usage_incomplete = snapshot.incomplete || !snapshot.steps.is_empty();
        let notes = &mut generation.binding.notes;
        if generation.usage_incomplete {
            if !notes.contains(&AdapterNote::UsageUnreadable) {
                notes.push(AdapterNote::UsageUnreadable);
            }
        } else {
            notes.retain(|note| *note != AdapterNote::UsageUnreadable);
        }
        Ok(())
    }
}

async fn send_first(
    endpoint: &Endpoint,
    id: &str,
    snapshot: &Mutex<Snapshot>,
    mut message: tokio::sync::mpsc::UnboundedReceiver<String>,
) {
    if let Some(message) = message.recv().await
        && endpoint.prompt(id, &message).await.is_err()
    {
        snapshot.lock().expect("OpenCode reports poisoned").unsent = true;
    }
}

async fn follow(
    endpoint: Endpoint,
    id: String,
    snapshot: Arc<Mutex<Snapshot>>,
    boundary: i64,
    ready: mpsc::SyncSender<()>,
    mut drain: tokio::sync::mpsc::UnboundedReceiver<mpsc::SyncSender<()>>,
) {
    let mut ready = Some(ready);
    loop {
        if let Ok((mut stream, mut pending)) =
            tokio::time::timeout(CONNECT_BOUND, connect(&endpoint))
                .await
                .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
        {
            if let Some(ready) = ready.take() {
                let _ = ready.send(());
            }
            for_each_event(&mut pending, |event| {
                receive_event(&endpoint, &id, &snapshot, boundary, &event);
            });
            reconcile(&endpoint, &id, &snapshot, boundary).await;
            let mut reconcile_at = tokio::time::Instant::now() + RECONCILE_EVERY;
            loop {
                tokio::select! {
                    chunk = stream.chunk() => {
                        let Ok(Some(chunk)) = chunk else { break };
                        if pending.len().saturating_add(chunk.len()) > MAX_EVENT_BYTES {
                            break;
                        }
                        pending.extend_from_slice(&chunk);
                        for_each_event(&mut pending, |event| {
                            if receive_event(&endpoint, &id, &snapshot, boundary, &event) {
                                reconcile_at = tokio::time::Instant::now();
                            }
                        });
                    }
                    () = tokio::time::sleep_until(reconcile_at) => {
                        reconcile(&endpoint, &id, &snapshot, boundary).await;
                        reconcile_at = tokio::time::Instant::now() + RECONCILE_EVERY;
                    }
                    Some(done) = drain.recv() => {
                        reconcile(&endpoint, &id, &snapshot, boundary).await;
                        let _ = done.send(());
                        reconcile_at = tokio::time::Instant::now() + RECONCILE_EVERY;
                    }
                }
            }
        }
        {
            let mut state = snapshot.lock().expect("OpenCode reports poisoned");
            state.state = Some(AdapterState::Unknown);
            state.incomplete = true;
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
}

async fn connect(endpoint: &Endpoint) -> io::Result<(reqwest::Response, Vec<u8>)> {
    let mut stream = endpoint.events().await?;
    let mut buffer = Vec::new();
    loop {
        let chunk = stream
            .chunk()
            .await
            .map_err(io::Error::other)?
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        if buffer.len().saturating_add(chunk.len()) > MAX_EVENT_BYTES {
            return Err(io::ErrorKind::InvalidData.into());
        }
        buffer.extend_from_slice(&chunk);
        while let Some(newline) = buffer.iter().position(|byte| *byte == b'\n') {
            let line = &buffer[..newline];
            let Some(data) = line.strip_prefix(b"data:") else {
                buffer.drain(..=newline);
                continue;
            };
            let event: Value = serde_json::from_slice(data).map_err(io::Error::other)?;
            if event["type"] != "server.connected" {
                return Err(io::ErrorKind::InvalidData.into());
            }
            buffer.drain(..=newline);
            return Ok((stream, buffer));
        }
    }
}

fn for_each_event(buffer: &mut Vec<u8>, mut consume: impl FnMut(Value)) {
    let mut offset = 0;
    while let Some(newline) = buffer[offset..].iter().position(|byte| *byte == b'\n') {
        let line = &buffer[offset..offset + newline];
        if let Some(data) = line.strip_prefix(b"data:")
            && let Ok(event) = serde_json::from_slice(data)
        {
            consume(event);
        }
        offset += newline + 1;
    }
    buffer.drain(..offset);
}

/// Whether the event ends a turn. Only the next look says whether it left something open.
fn receive_event(
    endpoint: &Endpoint,
    id: &str,
    snapshot: &Mutex<Snapshot>,
    boundary: i64,
    event: &Value,
) -> bool {
    let data = &event["data"];
    // OpenCode names no location where a turn starts or ends, only the session.
    let elsewhere = event.get("location").is_some_and(|location| {
        !location["directory"]
            .as_str()
            .is_some_and(|path| endpoint.matches_location(Path::new(path)))
    });
    if data["sessionID"].as_str() != Some(id) || elsewhere {
        return false;
    }
    let Some(at) = event["created"].as_i64().filter(|at| *at >= boundary) else {
        return false;
    };
    let mut state = snapshot.lock().expect("OpenCode reports poisoned");
    let turn = match event["type"].as_str() {
        Some("session.execution.started") => Turn::Started,
        Some("session.execution.succeeded") => Turn::Succeeded,
        Some("session.execution.failed") => Turn::Failed,
        Some("session.execution.interrupted") => Turn::Interrupted,
        Some("session.step.ended" | "session.step.failed") => {
            if let (Some(id), Some(usage)) = (
                message_id(&data["assistantMessageID"]),
                tokens(&data["tokens"]),
            ) && state.steps.len() < MAX_RECORDS
            {
                state.steps.insert(id.to_owned(), usage);
            } else {
                state.incomplete = true;
            }
            return false;
        }
        Some("session.model.selected") => {
            if let Some(model) = Model::read(&data["model"]) {
                state.model = Some(model);
            }
            return false;
        }
        _ => return false,
    };
    state.confirmed = true;
    state.finished = None;
    if matches!(turn, Turn::Started) {
        state.heard = None;
        state.state = Some(AdapterState::Running);
        return false;
    }
    state.heard = Some((turn, at));
    true
}

async fn reconcile(endpoint: &Endpoint, id: &str, snapshot: &Mutex<Snapshot>, boundary: i64) {
    let Some(session) = endpoint.session(id).await else {
        let mut snapshot = snapshot.lock().expect("OpenCode reports poisoned");
        snapshot.state = Some(AdapterState::Unknown);
        snapshot.incomplete = true;
        return;
    };
    let steps = snapshot
        .lock()
        .expect("OpenCode reports poisoned")
        .steps
        .clone();
    let (result, active, permissions, forms) = tokio::join!(
        messages(endpoint, id, boundary, &steps),
        endpoint.active(),
        endpoint.permissions(),
        endpoint.forms(),
    );
    let mut snapshot = snapshot.lock().expect("OpenCode reports poisoned");
    if session.model.is_some() {
        snapshot.model = session.model;
    }
    if let (Ok(active), Ok(permissions), Ok(forms)) = (active, permissions, forms)
        && let (Some(active), Some(permissions), Some(forms)) = (
            active["data"].as_object(),
            permissions["data"].as_array(),
            forms["data"].as_array(),
        )
    {
        let waits = snapshot.waits_for_person(permissions, forms, Instant::now());
        let runs = active.contains_key(id);
        snapshot.state = Some(if waits {
            AdapterState::WaitingApproval
        } else if runs {
            AdapterState::Running
        } else {
            AdapterState::WaitingInput
        });
        // A subagent or an MCP server can still ask after the session's own turn has ended.
        if !runs && permissions.is_empty() && forms.is_empty() && snapshot.heard.is_some() {
            snapshot.finished = snapshot.heard.take();
        }
    } else {
        snapshot.state = Some(AdapterState::Unknown);
    }
    if let Ok((records, mut complete)) = result {
        snapshot.confirmed |= !records.is_empty();
        for record in records {
            if snapshot.records.len() >= MAX_RECORDS && !snapshot.records.contains_key(&record.id) {
                complete = false;
                break;
            }
            snapshot.steps.remove(&record.id);
            snapshot.records.insert(record.id.clone(), record);
        }
        snapshot.incomplete = !complete || !snapshot.steps.is_empty();
    } else {
        snapshot.incomplete = true;
    }
}

async fn messages(
    endpoint: &Endpoint,
    id: &str,
    boundary: i64,
    steps: &BTreeMap<String, AdapterTokens>,
) -> io::Result<(Vec<UsageRecord>, bool)> {
    let mut records = Vec::new();
    let mut cursor = None;
    let mut complete = true;
    for _ in 0..MAX_MESSAGE_PAGES {
        let result = endpoint.messages(id, cursor.as_deref()).await?;
        let entries = result["data"]
            .as_array()
            .ok_or(io::ErrorKind::InvalidData)?;
        let mut past_boundary = false;
        for message in entries {
            let Some(created) = message["time"]["created"].as_i64() else {
                complete = false;
                continue;
            };
            if created < boundary {
                past_boundary = true;
                continue;
            }
            if let Some(record) = response_record(message, steps) {
                records.push(record);
            } else if message.get("finish").is_some() || message.get("error").is_some() {
                complete = false;
            }
        }
        let next = result["cursor"]["next"].as_str().map(str::to_owned);
        if past_boundary || next.is_none() {
            return Ok((records, complete));
        }
        if cursor == next {
            break;
        }
        cursor = next;
    }
    Ok((records, false))
}

fn tokens(value: &Value) -> Option<AdapterTokens> {
    let reasoning = value["reasoning"].as_u64()?;
    Some(AdapterTokens {
        input_tokens: value["input"].as_u64()?,
        cache_read_tokens: value["cache"]["read"].as_u64()?,
        cache_write_tokens: value["cache"]["write"].as_u64()?,
        output_tokens: value["output"].as_u64()?.checked_add(reasoning)?,
        reasoning_tokens: Some(reasoning),
    })
}

fn message_id(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|id| id.starts_with("msg_") && id.len() <= 200)
}

fn response_record(
    message: &Value,
    steps: &BTreeMap<String, AdapterTokens>,
) -> Option<UsageRecord> {
    if message["type"].as_str()? != "assistant" {
        return None;
    }
    let id = message_id(&message["id"])?;
    let at = message["time"]["completed"]
        .as_i64()
        .or_else(|| message["time"]["created"].as_i64())?;
    let provider = message["model"]["providerID"].as_str()?;
    let model = message["model"]["id"].as_str()?;
    let model = format!("{provider}/{model}");
    if model.len() > 200 || model.chars().any(char::is_control) {
        return None;
    }
    Some(UsageRecord {
        id: id.into(),
        model,
        hour: at.div_euclid(3_600_000) * 3_600_000,
        at,
        tokens: tokens(&message["tokens"]).or_else(|| steps.get(id).cloned())?,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use tokio::{
        io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

    use super::*;
    use crate::{
        agents::claude::LaunchedGeneration,
        wire::agents::{AccountClient, AdapterBinding, AdapterSession, AdapterSessionMode},
    };

    #[tokio::test]
    async fn event_connection_requires_the_pinned_ready_frame_and_bounds_pending_bytes() {
        let root = tempfile::tempdir().unwrap();
        let working_dir = root.path().canonicalize().unwrap();
        let ready = b": opening stream\nevent: server.connected\ndata: {\"type\":\"server.connected\",\"data\":{}}\n\n"
            .to_vec();
        for (body, accepted) in [
            (ready, true),
            (b"data: {\"type\":\"unrelated\"}\n\n".to_vec(), false),
            (vec![b'x'; MAX_EVENT_BYTES + 1], false),
        ] {
            let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .await
                .unwrap();
            let endpoint = Endpoint::fixture(
                &format!("http://{}", listener.local_addr().unwrap()),
                working_dir.clone(),
            );
            let server = tokio::spawn(async move {
                let (stream, _) = listener.accept().await.unwrap();
                let mut request = BufReader::new(stream);
                let mut line = String::new();
                assert!(request.read_line(&mut line).await.unwrap() > 0);
                assert_eq!(line.trim_end(), "GET /api/event HTTP/1.1");
                while line != "\r\n" {
                    line.clear();
                    assert!(request.read_line(&mut line).await.unwrap() > 0);
                }
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let stream = request.get_mut();
                stream.write_all(response.as_bytes()).await.unwrap();
                let _ = stream.write_all(&body).await;
            });
            let result = tokio::time::timeout(CONNECT_BOUND, connect(&endpoint))
                .await
                .unwrap();
            assert_eq!(result.is_ok(), accepted);
            drop(result);
            tokio::time::timeout(CONNECT_BOUND, server)
                .await
                .unwrap()
                .unwrap();
        }
    }

    #[tokio::test]
    async fn reconnect_recovers_current_usage_and_permission_state_from_the_owned_server() {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().canonicalize().unwrap();
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let endpoint = Endpoint::fixture(
            &format!("http://{}", listener.local_addr().unwrap()),
            cwd.clone(),
        );
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/opencode/v2/usage.json"
        ))
        .unwrap();
        let mut old = fixture["messages"][0].clone();
        old["id"] = json!("msg_previous_generation");
        old["time"]["created"] = json!(999);
        let server = tokio::spawn(async move {
            let mut connections = 0;
            let mut event_stream = None;
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let mut stream = BufReader::new(stream);
                let mut line = String::new();
                assert!(stream.read_line(&mut line).await.unwrap() > 0);
                let request = line.split_ascii_whitespace().nth(1).unwrap().to_owned();
                while line != "\r\n" {
                    line.clear();
                    assert!(stream.read_line(&mut line).await.unwrap() > 0);
                }
                let mut stream = stream.into_inner();
                if request == "/api/event" {
                    connections += 1;
                    let handshake = "data: {\"type\":\"server.connected\",\"data\":{}}\n\n";
                    if connections == 1 {
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{handshake}",
                            handshake.len()
                        );
                        stream.write_all(response.as_bytes()).await.unwrap();
                    } else {
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{handshake}\r\n",
                            handshake.len()
                        );
                        stream.write_all(response.as_bytes()).await.unwrap();
                        event_stream = Some(stream);
                    }
                    continue;
                }
                let body = match request.split("?location").next().unwrap() {
                    "/api/session/ses_fixture" => {
                        json!({"data":{"id":"ses_fixture","location":{"directory":cwd},"time":{}}})
                    }
                    "/api/session/active" => json!({"data":{}}),
                    "/api/permission/request" if event_stream.is_some() => {
                        json!({"data":[{"id":"permission_fixture"}]})
                    }
                    "/api/permission/request" | "/api/form" => json!({"data":[]}),
                    "/api/session/ses_fixture/message?limit=50&type=assistant&order=desc"
                        if event_stream.is_some() =>
                    {
                        json!({"data":[fixture["messages"][0], old]})
                    }
                    "/api/session/ses_fixture/message?limit=50&type=assistant&order=desc" => {
                        json!({"data":[]})
                    }
                    _ => panic!("unexpected OpenCode request: {request}"),
                }
                .to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            }
        });
        let snapshot = Arc::new(Mutex::new(Snapshot::default()));
        let (ready, _startup) = mpsc::sync_channel(1);
        let (_drain, drainage) = tokio::sync::mpsc::unbounded_channel();
        let client = tokio::spawn(follow(
            endpoint,
            "ses_fixture".into(),
            Arc::clone(&snapshot),
            1000,
            ready,
            drainage,
        ));
        tokio::time::timeout(CONNECT_BOUND, async {
            loop {
                {
                    let state = snapshot.lock().unwrap();
                    if state.state == Some(AdapterState::WaitingApproval) {
                        assert!(state.confirmed);
                        assert!(!state.incomplete);
                        assert_eq!(state.records.len(), 1);
                        assert_eq!(state.records["msg_complete"].tokens.output_tokens, 19);
                        break;
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        client.abort();
        server.abort();
    }

    fn pending() -> Value {
        serde_json::from_str(include_str!(
            "../../../tests/fixtures/opencode/v2/pending.json"
        ))
        .unwrap()
    }

    fn generation(home: &Path) -> Generation {
        Generation::launched(LaunchedGeneration {
            binding: AdapterBinding {
                role_id: "role".into(),
                client: AccountClient::OpenCode2,
                session_mode: AdapterSessionMode::New,
                model: None,
                effort: None,
                session: AdapterSession {
                    client: AccountClient::OpenCode2,
                    id: None,
                    bound_by: None,
                    verification: AdapterVerification::Pending,
                    resumable: false,
                    bound_at: None,
                },
                state: AdapterState::Starting,
                state_since: timestamp(1000),
                idle_confirmed_at: None,
                limit: None,
                last_error: None,
                usage: None,
                notes: Vec::new(),
                gate_stop: None,
                profile: None,
            },
            generation: 1,
            home: home.to_owned(),
            previous: None,
            prompt_passed: false,
            reports_enabled: true,
        })
    }

    /// The routes one look reads, with the same answers every time.
    async fn serve(
        listener: TcpListener,
        cwd: std::path::PathBuf,
        active: Value,
        permissions: Value,
        forms: Value,
    ) {
        let session = json!({
            "id": "ses_fixture", "location": {"directory": cwd}, "time": {},
            "model": {"providerID": "standin", "id": "chosen", "variant": "deep"},
        });
        let messages = json!([]);
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let mut stream = BufReader::new(stream);
            let mut line = String::new();
            assert!(stream.read_line(&mut line).await.unwrap() > 0);
            let request = line.split_ascii_whitespace().nth(1).unwrap().to_owned();
            while line != "\r\n" {
                line.clear();
                assert!(stream.read_line(&mut line).await.unwrap() > 0);
            }
            let (route, query) = request.split_once('?').unwrap_or((&request, ""));
            let data = match route {
                "/api/session/ses_fixture" => &session,
                "/api/session/active" => &active,
                "/api/session/ses_fixture/message" => &messages,
                "/api/permission/request" | "/api/form" => {
                    assert!(query.starts_with("location%5Bdirectory%5D="), "{query}");
                    if route == "/api/form" {
                        &forms
                    } else {
                        &permissions
                    }
                }
                _ => panic!("unexpected OpenCode request: {request}"),
            };
            let body = json!({"data": data}).to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream
                .get_mut()
                .write_all(response.as_bytes())
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn a_turn_that_ends_with_something_open_is_finished_only_after_the_answer() {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().canonicalize().unwrap();
        let records = pending();
        let none = json!([]);
        let form = json!([records["question"]]);
        let read = json!([records["read"]]);
        for (auto, permissions, forms, expected) in [
            (false, &none, &form, AdapterState::WaitingApproval),
            (false, &read, &none, AdapterState::WaitingApproval),
            // `--auto` has not answered yet.
            (true, &read, &none, AdapterState::WaitingInput),
        ] {
            let snapshot = Mutex::new(Snapshot {
                auto,
                ..Snapshot::default()
            });
            let mut role = generation(&cwd);
            for (permissions, forms, state, finished) in [
                (permissions, forms, expected, false),
                (&none, &none, AdapterState::WaitingInput, true),
            ] {
                let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                    .await
                    .unwrap();
                let endpoint = Endpoint::fixture(
                    &format!("http://{}", listener.local_addr().unwrap()),
                    cwd.clone(),
                );
                let server = tokio::spawn(serve(
                    listener,
                    cwd.clone(),
                    json!({}),
                    permissions.clone(),
                    forms.clone(),
                ));
                if !finished {
                    let event = json!({
                        "type": "session.execution.succeeded",
                        "created": 2000,
                        "data": {"sessionID": "ses_fixture"},
                    });
                    assert!(receive_event(
                        &endpoint,
                        "ses_fixture",
                        &snapshot,
                        1000,
                        &event
                    ));
                    assert!(snapshot.lock().unwrap().finished.is_none());
                }
                tokio::time::timeout(
                    CONNECT_BOUND,
                    reconcile(&endpoint, "ses_fixture", &snapshot, 1000),
                )
                .await
                .unwrap();
                server.abort();
                snapshot
                    .lock()
                    .unwrap()
                    .apply("ses_fixture", &mut role, |_| Ok(()))
                    .unwrap();
                assert_eq!(role.binding.state, state);
                // The end keeps its own time, not that of the answer.
                assert_eq!(
                    role.turn.end.as_ref().map(|end| (end.at, end.outcome)),
                    finished.then_some((2000, TurnOutcome::Done))
                );
                assert_eq!(
                    role.binding.idle_confirmed_at,
                    finished.then(|| timestamp(2000))
                );
            }
        }
    }

    /// The frames as OpenCode 2.4.1 and 2.5.1 send them, with made-up ids and times.
    #[test]
    fn a_turn_starts_and_ends_by_events_that_name_no_location() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::fixture("http://127.0.0.1:1", root.path().canonicalize().unwrap());
        let snapshot = Mutex::new(Snapshot::default());
        let started = json!({
            "id": "evt_started",
            "created": 1000,
            "type": "session.execution.started",
            "data": {"sessionID": "ses_fixture"},
            "durable": {"aggregateID": "ses_fixture", "seq": 2, "version": 1},
        });
        let ended = json!({
            "id": "evt_ended",
            "created": 2000,
            "type": "session.execution.succeeded",
            "data": {"sessionID": "ses_fixture"},
            "durable": {"aggregateID": "ses_fixture", "seq": 23, "version": 1},
        });
        let hears = |id: &str, event: &Value| receive_event(&endpoint, id, &snapshot, 1000, event);

        assert!(!hears("ses_fixture", &started));
        assert_eq!(snapshot.lock().unwrap().state, Some(AdapterState::Running));

        assert!(!hears("ses_neighbor", &ended));
        for location in [json!({"directory": other.path()}), json!({}), Value::Null] {
            let mut event = ended.clone();
            event["location"] = location;
            assert!(!hears("ses_fixture", &event));
        }
        assert!(snapshot.lock().unwrap().heard.is_none());

        assert!(hears("ses_fixture", &ended));
        assert!(matches!(
            snapshot.lock().unwrap().heard,
            Some((Turn::Succeeded, 2000))
        ));
    }

    /// When the chosen model disappears, the client moves the session to another one by itself.
    #[test]
    fn the_tab_shows_the_model_the_session_really_has() {
        let root = tempfile::tempdir().unwrap();
        let endpoint = Endpoint::fixture("http://127.0.0.1:1", root.path().canonicalize().unwrap());
        let snapshot = Mutex::new(Snapshot::default());
        let mut role = generation(root.path());
        role.binding.model = Some("standin/chosen".into());
        role.binding.effort = Some("deep".into());
        role.session_model = Model::picked(Some("standin/chosen"), Some("deep")).unwrap();
        role.model_before = Model::picked(Some("standin/earlier"), None).unwrap();
        let selected = json!({
            "id": "evt_selected",
            "created": 2000,
            "type": "session.model.selected",
            "data": {
                "sessionID": "ses_fixture",
                "model": {"providerID": "opencode", "id": "made-up-free"},
                "previous": {"providerID": "standin", "id": "chosen", "variant": "deep"},
            },
            "durable": {"aggregateID": "ses_fixture", "seq": 24, "version": 1},
        });
        for (session, model, effort) in [
            ("ses_neighbor", "standin/chosen", Some("deep")),
            ("ses_fixture", "opencode/made-up-free", None),
        ] {
            assert!(!receive_event(
                &endpoint, session, &snapshot, 1000, &selected
            ));
            snapshot
                .lock()
                .unwrap()
                .apply("ses_fixture", &mut role, |_| Ok(()))
                .unwrap();
            let mut shown = role.binding.clone();
            role.session_model.as_ref().unwrap().show(&mut shown);
            assert_eq!(shown.model.as_deref(), Some(model));
            assert_eq!(shown.effort.as_deref(), effort);
            // What the launch changed is said until the client changes the model again.
            assert_eq!(role.model_before.is_some(), session == "ses_neighbor");
        }
        // The next launch still names what the person chose.
        assert_eq!(role.binding.model.as_deref(), Some("standin/chosen"));
        assert_eq!(role.binding.effort.as_deref(), Some("deep"));
    }

    #[tokio::test]
    async fn a_form_or_a_request_left_open_makes_the_role_wait_for_the_person() {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().canonicalize().unwrap();
        let records = pending();
        let [question, elicitation, read, required] =
            ["question", "elicitation", "read", "required"].map(|name| json!([records[name]]));
        let none = json!([]);
        for (auto, permissions, forms, expected) in [
            (false, &none, &none, AdapterState::Running),
            (false, &none, &question, AdapterState::WaitingApproval),
            (true, &none, &question, AdapterState::WaitingApproval),
            (true, &none, &elicitation, AdapterState::WaitingApproval),
            (false, &read, &none, AdapterState::WaitingApproval),
            (true, &read, &none, AdapterState::Running),
            (true, &required, &none, AdapterState::WaitingApproval),
            (false, &none, &Value::Null, AdapterState::Unknown),
        ] {
            let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                .await
                .unwrap();
            let endpoint = Endpoint::fixture(
                &format!("http://{}", listener.local_addr().unwrap()),
                cwd.clone(),
            );
            let server = tokio::spawn(serve(
                listener,
                cwd.clone(),
                json!({"ses_fixture":{"type":"running"}}),
                permissions.clone(),
                forms.clone(),
            ));
            let snapshot = Mutex::new(Snapshot {
                auto,
                ..Snapshot::default()
            });
            tokio::time::timeout(
                CONNECT_BOUND,
                reconcile(&endpoint, "ses_fixture", &snapshot, 1000),
            )
            .await
            .unwrap();
            assert_eq!(snapshot.lock().unwrap().state, Some(expected), "{auto}");
            assert_eq!(
                snapshot.lock().unwrap().model,
                Model::picked(Some("standin/chosen"), Some("deep")).unwrap()
            );
            server.abort();
        }
    }

    /// The stream breaks off when the generation ends its server, and the reader takes that for an
    /// unknown state and usage it could not read.
    #[test]
    fn the_end_of_the_server_does_not_change_what_was_read_before_it() {
        let root = tempfile::tempdir().unwrap();
        let read = Arc::new(Mutex::new(Snapshot {
            state: Some(AdapterState::WaitingInput),
            confirmed: true,
            ..Snapshot::default()
        }));
        let (stop, mut stopped) = tokio::sync::oneshot::channel();
        let (drain, _) = tokio::sync::mpsc::unbounded_channel();
        let (first, _) = tokio::sync::mpsc::unbounded_channel();
        let mut monitor = Monitor {
            session: "ses_fixture".into(),
            snapshot: read.clone(),
            stop: Some(stop),
            drain,
            first,
            endpoint: Endpoint::fixture("http://127.0.0.1:9", root.path().to_owned()),
        };
        monitor.detach();
        assert!(stopped.try_recv().is_ok());
        {
            let mut late = read.lock().unwrap();
            late.state = Some(AdapterState::Unknown);
            late.incomplete = true;
        }
        // An end that is tried again finds no server to ask.
        monitor.reconcile_at_exit();
        let mut role = generation(root.path());
        monitor.apply(&mut role, |_| Ok(())).unwrap();
        assert_eq!(role.binding.session.id.as_deref(), Some("ses_fixture"));
        assert_eq!(role.binding.state, AdapterState::WaitingInput);
        assert!(!role.usage_incomplete);
    }

    #[test]
    fn a_request_auto_never_answers_counts_after_the_grace() {
        let records = pending();
        let read = [records["read"].clone()];
        let mut other = read.clone();
        other[0]["id"] = json!("per_other");
        let mut snapshot = Snapshot {
            auto: true,
            ..Snapshot::default()
        };
        let first = Instant::now();
        assert!(!snapshot.waits_for_person(&read, &[], first));
        // Another request starts its own time, and an answered one is forgotten.
        assert!(!snapshot.waits_for_person(&other, &[], first + AUTO_REPLY));
        assert!(!snapshot.waits_for_person(&read, &[], first + AUTO_REPLY));
        assert!(snapshot.waits_for_person(&read, &[], first + AUTO_REPLY * 2));
        assert!(!snapshot.waits_for_person(&[], &[], first + AUTO_REPLY * 3));
    }

    #[test]
    fn ended_and_failed_steps_count_visible_and_reasoning_under_the_same_response_id() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../tests/fixtures/opencode/v2/usage.json"
        ))
        .unwrap();
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().canonicalize().unwrap();
        let endpoint = Endpoint::fixture("http://127.0.0.1:1", cwd.clone());
        let snapshot = Mutex::new(Snapshot::default());
        for step in fixture["steps"].as_array().unwrap() {
            let mut event = step.clone();
            event["location"] = json!({"directory": cwd});
            receive_event(&endpoint, "ses_neighbor", &snapshot, 1000, &event);
            receive_event(&endpoint, "ses_fixture", &snapshot, 1008, &event);
        }
        assert!(snapshot.lock().unwrap().steps.is_empty());
        for step in fixture["steps"].as_array().unwrap() {
            let mut event = step.clone();
            event["location"] = json!({"directory": cwd});
            receive_event(&endpoint, "ses_fixture", &snapshot, 1000, &event);
            receive_event(&endpoint, "ses_fixture", &snapshot, 1000, &event);
        }
        let snapshot = snapshot.into_inner().unwrap();
        assert_eq!(snapshot.steps.len(), 2);
        assert!(snapshot.incomplete);
        for message in &fixture["messages"].as_array().unwrap()[..2] {
            let record = response_record(message, &snapshot.steps).unwrap();
            assert_eq!(record.tokens.output_tokens, 19);
            assert_eq!(record.tokens.reasoning_tokens, Some(7));
            let mut replay = message.clone();
            replay["tokens"] = fixture["steps"]
                .as_array()
                .unwrap()
                .iter()
                .find(|step| step["data"]["assistantMessageID"] == message["id"])
                .unwrap()["data"]["tokens"]
                .clone();
            let duplicate = response_record(&replay, &BTreeMap::new()).unwrap();
            assert_eq!(duplicate.id, record.id);
            assert_eq!(duplicate.tokens, record.tokens);
        }
        assert!(response_record(&fixture["messages"][2], &snapshot.steps).is_none());
    }
}
