//! A durable FIFO of complete turns and the Claude stream-JSON transport.

use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender, TryRecvError},
    },
    time::{Duration, Instant},
};

use ade_platform::{
    Delivery, LaunchSpec, Paths, PipedStdio, Platform, PlatformError, ProcessTree, PtyControl,
    PtyInput, PtySize, Signal, StopReport, TerminalState,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    ipc::{error, internal},
    wire::{
        agents::{
            DialogueTurnAction, DialogueTurnResult, ManagedApprovalView, ManagedTurnState as State,
            ManagedTurnView,
        },
        common::{Error, ErrorCode},
        tasks::TaskActor,
    },
};

type Failure = Error<ErrorCode>;
const MAX_PROMPT_BYTES: usize = 64 * 1024;
const MAX_FRAME_BYTES: u64 = 8 * 1024 * 1024;
const QUEUE_LIMIT: usize = 32;
const MAIL_PROMPT: &str =
    "ADE inbox notice: You have unread role mail. Read it with `ade mail inbox`.";

pub(crate) const FLAGS: &[&str] = &[
    "--print",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--verbose",
    "--replay-user-messages",
    "--permission-prompt-tool",
    "stdio",
];

#[derive(Clone, Serialize, Deserialize)]
struct Turn {
    view: ManagedTurnView,
    text: Option<String>,
    digest: [u8; 32],
    /// The role or session whose brief this is; absent for the person's own turns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    from: Option<TaskActor>,
}

impl Turn {
    fn new(id: Uuid, text: &str, mail: bool) -> Self {
        Self {
            view: ManagedTurnView {
                id,
                state: State::Queued,
                mail,
            },
            text: Some(text.into()),
            digest: Sha256::digest(text.as_bytes()).into(),
            from: None,
        }
    }

    fn finish(&mut self, state: State) {
        self.view.state = state;
        self.text = None;
    }

    fn active(&self) -> bool {
        matches!(
            self.view.state,
            State::Submitting | State::Running | State::Unknown
        )
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Queue(Vec<Turn>);

impl Queue {
    pub(crate) fn load(path: &Path) -> io::Result<Self> {
        match fs::read(path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(cause) if cause.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(cause) => Err(cause),
        }
    }

    pub(crate) fn save(&self, paths: &dyn Paths, path: &Path) -> Result<(), Failure> {
        let body = serde_json::to_vec(self).map_err(|_| internal())?;
        crate::lan::records::write_private(paths, path, &body).map_err(|_| internal())
    }

    pub(crate) fn recover(&mut self, transcript: Option<&Path>) {
        let Some(turn) = self.0.iter_mut().find(|turn| turn.active()) else {
            return;
        };
        if turn.view.state == State::Running
            || transcript.is_some_and(|path| recorded(path, turn.view.id))
        {
            turn.finish(State::Interrupted);
        } else {
            turn.finish(State::Unknown);
        }
    }

    pub(crate) fn initial(&mut self, text: &str, from: Option<TaskActor>) {
        // The launch prompt joins the same FIFO as messages from the composer.
        if !text.trim().is_empty() {
            self.0.push(Turn {
                from,
                ..Turn::new(Uuid::now_v7(), text, false)
            });
        }
    }

    /// The turns the person did not write: the id, whether it is a mail notice, whose id is
    /// the message's, and who sent the brief.
    pub(crate) fn sent_by_others(&self) -> impl Iterator<Item = (Uuid, bool, Option<&TaskActor>)> {
        self.0
            .iter()
            .filter(|turn| turn.view.mail || turn.from.is_some())
            .map(|turn| (turn.view.id, turn.view.mail, turn.from.as_ref()))
    }

    fn queued(&self) -> usize {
        self.0
            .iter()
            .filter(|turn| turn.view.state == State::Queued)
            .count()
    }

    pub(crate) fn view(&self, id: Option<Uuid>, online: bool) -> DialogueTurnResult {
        DialogueTurnResult {
            online,
            queued: self.queued(),
            current: self
                .0
                .iter()
                .find(|turn| turn.active())
                .or_else(|| {
                    self.0
                        .iter()
                        .rev()
                        .find(|turn| turn.view.state != State::Queued)
                })
                .map(|turn| turn.view.clone()),
            submission: id
                .and_then(|id| self.0.iter().find(|turn| turn.view.id == id))
                .map(|turn| turn.view.clone()),
            approval: None,
        }
    }
}

fn recorded(path: &Path, id: Uuid) -> bool {
    let Ok(file) = File::open(path) else {
        return false;
    };
    let id = id.to_string();
    let mut reader = BufReader::new(file);
    let mut bytes = Vec::new();
    loop {
        let Ok(n) = reader
            .by_ref()
            .take(MAX_FRAME_BYTES + 1)
            .read_until(b'\n', &mut bytes)
        else {
            return false;
        };
        if n == 0 {
            return false;
        }
        if n as u64 <= MAX_FRAME_BYTES
            && let Ok(frame) = serde_json::from_slice::<Value>(&bytes)
            && frame["type"] == "user"
            && frame["uuid"].as_str() == Some(id.as_str())
        {
            return true;
        }
        if bytes.last() != Some(&b'\n') && reader.skip_until(b'\n').is_err() {
            return false;
        }
        bytes.clear();
    }
}

#[derive(Default)]
struct TransportState {
    ready: bool,
    vendor_busy: bool,
    fault: bool,
    approvals: VecDeque<Approval>,
    /// The request `permission` last named as waiting.
    named: Option<String>,
}

/// What became of the vendor's permission requests since the last look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Permission {
    /// A request the owner was not asked before waits now.
    Asked,
    /// The same request still waits.
    Waits,
    /// The last request was answered or withdrawn.
    Settled,
}

struct Approval {
    id: String,
    tool: String,
    input: Value,
}

impl Approval {
    fn view(&self) -> ManagedApprovalView {
        let input = self.input.to_string();
        let can_allow = input.len() <= 16_384 && self.tool != "AskUserQuestion";
        ManagedApprovalView {
            request_id: self.id.clone(),
            tool: self.tool.clone(),
            input: input.chars().take(16_384).collect(),
            can_allow,
        }
    }
}

pub(crate) struct Runtime {
    paths: Arc<dyn Paths>,
    path: PathBuf,
    queue: Queue,
    session: String,
    init: String,
    deadline: Instant,
    transport: TransportState,
    send: SyncSender<Value>,
    receive: Receiver<Value>,
}

impl Runtime {
    pub(crate) fn spawn(
        platform: &Platform,
        spec: &LaunchSpec,
        size: PtySize,
        session: String,
        path: PathBuf,
        mut queue: Queue,
        launch_prompt: Option<&str>,
    ) -> Result<(crate::ipc::control::callers::Child, Self), PlatformError> {
        let mut child = platform.processes.spawn_piped(
            spec,
            PipedStdio {
                stdin: true,
                stdout: true,
                stderr: false,
            },
        )?;
        if let Some(prompt) = launch_prompt {
            queue.initial(prompt, None);
        }
        if queue.save(platform.paths.as_ref(), &path).is_err() {
            let _ = child.tree.stop(Signal::Terminate, Duration::ZERO);
            return Err(PlatformError::Io {
                op: "save managed dialogue queue",
                source: io::Error::other("could not persist the launch"),
            });
        }
        let mut stdin = child.stdin.take().expect("requested Claude stdin");
        let stdout = child.stdout.take().expect("requested Claude stdout");
        let tree: Arc<dyn ProcessTree> = Arc::from(child.tree);
        let (send, writes) = mpsc::sync_channel::<Value>(8);
        let (frames, receive) = mpsc::sync_channel(16);
        let init = Uuid::now_v7().to_string();
        send.try_send(json!({
            "type": "control_request",
            "request_id": init,
            "request": {"subtype": "initialize"}
        }))
        .expect("new Claude transport queue");
        std::thread::spawn(move || {
            while let Ok(message) = writes.recv() {
                if serde_json::to_writer(&mut stdin, &message).is_err()
                    || stdin.write_all(b"\n").is_err()
                    || stdin.flush().is_err()
                {
                    break;
                }
            }
        });
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut bytes = Vec::new();
            while let Ok(n) = reader
                .by_ref()
                .take(MAX_FRAME_BYTES + 1)
                .read_until(b'\n', &mut bytes)
            {
                if n == 0 || n as u64 > MAX_FRAME_BYTES {
                    break;
                }
                let Ok(frame) = serde_json::from_slice::<Value>(&bytes) else {
                    break;
                };
                if matches!(
                    frame["type"].as_str(),
                    Some(
                        "user"
                            | "result"
                            | "system"
                            | "control_request"
                            | "control_response"
                            | "control_cancel_request"
                    )
                ) && frames.send(frame).is_err()
                {
                    break;
                }
                bytes.clear();
            }
        });
        Ok((
            crate::ipc::control::callers::Child {
                tree: tree.clone(),
                control: Box::new(ManagedControl {
                    tree,
                    size: Mutex::new(size),
                }),
                input: Box::new(NoTerminalInput),
            },
            Self {
                paths: platform.paths.clone(),
                path,
                queue,
                session,
                init,
                deadline: Instant::now() + Duration::from_secs(30),
                transport: TransportState::default(),
                send,
                receive,
            },
        ))
    }

    fn save(&mut self, next: Queue) -> Result<(), Failure> {
        if let Err(cause) = next.save(self.paths.as_ref(), &self.path) {
            self.transport.fault = true;
            return Err(cause);
        }
        self.queue = next;
        Ok(())
    }

    pub(crate) fn action(
        &mut self,
        action: &DialogueTurnAction,
    ) -> Result<DialogueTurnResult, Failure> {
        let id = match action {
            DialogueTurnAction::Status { id } => *id,
            DialogueTurnAction::Submit { id, text } => {
                let chars = text.chars().count();
                if id.get_version_num() != 4
                    || !(1..=16_384).contains(&chars)
                    || text.len() > MAX_PROMPT_BYTES
                    || text.trim().is_empty()
                    || text.contains('\0')
                {
                    return Err(error(
                        ErrorCode::InvalidArgument,
                        "Invalid managed turn",
                        false,
                        json!({"pointer": "/args/action"}),
                    ));
                }
                let turn = Turn::new(*id, text, false);
                if let Some(saved) = self.queue.0.iter().find(|saved| saved.view.id == *id) {
                    if saved.digest != turn.digest {
                        return Err(conflict("turn_id_reused"));
                    }
                } else {
                    if self.transport.fault || self.queue.queued() >= QUEUE_LIMIT {
                        return Err(conflict("turn_queue_unavailable"));
                    }
                    let mut next = self.queue.clone();
                    next.0.push(turn);
                    self.save(next)?;
                }
                Some(*id)
            }
            DialogueTurnAction::Decide { request_id, allow } => {
                let approval = self
                    .transport
                    .approvals
                    .front()
                    .filter(|approval| &approval.id == request_id && !self.transport.fault)
                    .ok_or_else(|| conflict("approval_changed"))?;
                if *allow && !approval.view().can_allow {
                    return Err(conflict("approval_requires_input"));
                }
                let response = if *allow {
                    json!({"behavior": "allow", "updatedInput": approval.input})
                } else {
                    json!({"behavior": "deny", "message": "The owner denied this action."})
                };
                self.send.try_send(json!({
                    "type": "control_response",
                    "response": {"subtype": "success", "request_id": request_id, "response": response}
                })).map_err(|_| conflict("turn_queue_unavailable"))?;
                self.transport.approvals.pop_front();
                None
            }
            DialogueTurnAction::Dismiss { id } => {
                let mut next = self.queue.clone();
                let turn = next
                    .0
                    .iter_mut()
                    .find(|turn| turn.view.id == *id && turn.view.state == State::Unknown)
                    .ok_or_else(|| conflict("turn_changed"))?;
                turn.finish(State::Interrupted);
                self.save(next)?;
                Some(*id)
            }
        };
        let mut view = self
            .queue
            .view(id, self.transport.ready && !self.transport.fault);
        if self.transport.fault
            && let Some(current) = &mut view.current
            && matches!(current.state, State::Submitting | State::Running)
        {
            current.state = State::Unknown;
        }
        view.approval = self
            .transport
            .approvals
            .front()
            .filter(|_| !self.transport.fault)
            .map(Approval::view);
        Ok(view)
    }

    /// `None` while nothing was asked since the last answer. The hook of the next request can
    /// come before the request itself, so this says nothing against it.
    pub(crate) fn permission(&mut self) -> Option<Permission> {
        let waits = self
            .transport
            .approvals
            .front()
            .filter(|_| !self.transport.fault)
            .map(|approval| approval.id.clone());
        let before = std::mem::replace(&mut self.transport.named, waits);
        match (&before, &self.transport.named) {
            (None, None) => None,
            (Some(_), None) => Some(Permission::Settled),
            (before, now) if *before == *now => Some(Permission::Waits),
            _ => Some(Permission::Asked),
        }
    }

    pub(crate) fn noticed(&self) -> Vec<String> {
        self.queue
            .0
            .iter()
            .filter(|turn| turn.view.mail)
            .map(|turn| turn.view.id.to_string())
            .collect()
    }

    pub(crate) fn idle(&self) -> bool {
        self.transport.ready
            && !self.transport.vendor_busy
            && !self.transport.fault
            && self.transport.approvals.is_empty()
            && !self
                .queue
                .0
                .iter()
                .any(|turn| turn.active() || turn.view.state == State::Queued)
    }

    pub(crate) fn tick(&mut self, mail: Option<Uuid>, held: bool) -> Result<(), Failure> {
        for _ in 0..64 {
            match self.receive.try_recv() {
                Ok(frame) => self.frame(&frame)?,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.transport.fault = true;
                    break;
                }
            }
        }
        if !self.transport.ready && Instant::now() >= self.deadline {
            self.transport.fault = true;
        }
        if self.transport.fault
            || !self.transport.ready
            || self.transport.vendor_busy
            || held
            || !self.transport.approvals.is_empty()
            || self.queue.0.iter().any(Turn::active)
        {
            return Ok(());
        }
        let mut next = self.queue.clone();
        if self.idle()
            && let Some(id) = mail
        {
            next.0.push(Turn::new(id, MAIL_PROMPT, true));
        }
        let Some(turn) = next
            .0
            .iter_mut()
            .find(|turn| turn.view.state == State::Queued)
        else {
            return Ok(());
        };
        let message = json!({
            "type": "user",
            "uuid": turn.view.id,
            "session_id": self.session,
            "parent_tool_use_id": null,
            "client_composed": true,
            "message": {"role": "user", "content": turn.text}
        });
        turn.view.state = State::Submitting;
        self.save(next)?;
        if self.send.try_send(message).is_err() {
            self.transport.fault = true;
        }
        Ok(())
    }

    fn frame(&mut self, frame: &Value) -> Result<(), Failure> {
        if frame["session_id"]
            .as_str()
            .is_some_and(|session| session != self.session)
        {
            self.transport.fault = true;
            return Ok(());
        }
        let kind = frame["type"].as_str();
        let request_id = frame["request_id"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 256);
        match kind {
            Some("control_response") if frame["response"]["request_id"] == self.init => {
                self.transport.ready = frame["response"]["subtype"] == "success";
                self.transport.fault |= !self.transport.ready;
                let response = &frame["response"]["response"];
                self.transport.vendor_busy = response["resumes_deferred_tool"] == true
                    || matches!(
                        response["session_state"].as_str(),
                        Some("running" | "requires_action")
                    );
            }
            Some("system") if frame["subtype"] == "session_state_changed" => {
                self.transport.vendor_busy = frame["state"] != "idle";
            }
            Some("control_request") => {
                let request = &frame["request"];
                if let (Some(id), Some(tool)) = (request_id, request["tool_name"].as_str())
                    && request["subtype"] == "can_use_tool"
                    && request["input"].is_object()
                    && tool.len() <= 256
                    && self.transport.approvals.len() < QUEUE_LIMIT
                {
                    if self
                        .transport
                        .approvals
                        .iter()
                        .any(|approval| approval.id == id)
                    {
                        return Ok(());
                    }
                    self.transport.approvals.push_back(Approval {
                        id: id.into(),
                        tool: tool.into(),
                        input: request["input"].clone(),
                    });
                } else {
                    self.transport.fault = true;
                }
            }
            Some("control_cancel_request") => {
                self.transport
                    .approvals
                    .retain(|approval| Some(approval.id.as_str()) != request_id);
            }
            Some("user" | "result") => {
                let mut next = self.queue.clone();
                let Some(turn) = next.0.iter_mut().find(|turn| turn.active()) else {
                    return Ok(());
                };
                let id = turn.view.id.to_string();
                if frame["session_id"] != self.session {
                    return Ok(());
                }
                if kind == Some("user")
                    && turn.view.state == State::Submitting
                    && frame["uuid"] == id
                    && frame["isReplay"] == true
                {
                    turn.view.state = State::Running;
                } else if kind == Some("result")
                    && (frame["user_message_uuid"] == id
                        || frame["user_message_uuids"]
                            .as_array()
                            .is_some_and(|ids| ids.iter().any(|value| value == &id)))
                {
                    self.transport.approvals.clear();
                    turn.finish(
                        if frame["subtype"] == "success" && frame["is_error"] != true {
                            State::Complete
                        } else {
                            State::Failed
                        },
                    );
                } else {
                    return Ok(());
                }
                self.save(next)?;
            }
            _ => {}
        }
        Ok(())
    }
}

pub(crate) fn queue_path(paths: &dyn Paths, terminal: &str, session: Uuid) -> PathBuf {
    paths
        .dirs()
        .state
        .join("managed-turns")
        .join(terminal)
        .join(format!("{session}.json"))
}

pub(crate) fn conflict(reason: &str) -> Failure {
    error(
        ErrorCode::Conflict,
        "The managed dialogue is unavailable for this action",
        true,
        json!({"reason": reason}),
    )
}

struct NoTerminalInput;

impl PtyInput for NoTerminalInput {
    fn write(&mut self, _: &[u8], _: Duration) -> Result<usize, PlatformError> {
        Err(PlatformError::Closed {
            what: "managed dialogue terminal input",
        })
    }
}

struct ManagedControl {
    tree: Arc<dyn ProcessTree>,
    size: Mutex<PtySize>,
}

impl PtyControl for ManagedControl {
    fn resize(&self, size: PtySize) -> Result<(), PlatformError> {
        *self.size.lock().expect("managed size poisoned") = size;
        Ok(())
    }

    fn size(&self) -> PtySize {
        *self.size.lock().expect("managed size poisoned")
    }

    fn interrupt_foreground(&self) -> Result<Delivery, PlatformError> {
        self.tree.signal(Signal::Interrupt)?;
        Ok(Delivery::Sent)
    }

    fn close(&self, grace: Duration) -> Result<StopReport, PlatformError> {
        self.tree.stop(Signal::Terminate, grace)
    }

    fn detach_output(&self) {}

    fn state(&self) -> TerminalState {
        if self.tree.try_wait().is_ok_and(|status| status.is_some()) {
            TerminalState::Closed
        } else {
            TerminalState::Open
        }
    }
}

#[cfg(test)]
#[path = "managed_tests.rs"]
mod tests;
