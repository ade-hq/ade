//! A durable FIFO of complete turns and the Claude stream-JSON transport.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs::{self, File},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, Ordering},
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

use super::{
    claude::{LimitRefusal, used_up_until},
    overload::{OVERLOADED, Overload},
};
use crate::{
    ipc::{error, internal},
    supervisor::now,
    wire::{
        agents::{
            DialogueTurnAction, DialogueTurnResult, ManagedAllowAfter, ManagedAnswer,
            ManagedApprovalField, ManagedApprovalView, ManagedInputPart, ManagedTurnState as State,
            ManagedTurnView, ManagedWaitingTurn, ManagedWithdrawnTurn,
        },
        common::{Error, ErrorCode},
        tasks::TaskActor,
    },
};

type Failure = Error<ErrorCode>;
const MAX_PROMPT_BYTES: usize = 64 * 1024;
const MAX_FRAME_BYTES: u64 = 8 * 1024 * 1024;
const QUEUE_LIMIT: usize = 32;
/// Every limit of a request counts the UTF-8 bytes of its input's JSON text. The status is
/// read each second, so it carries this much and `Input` reads the rest.
const SHOWN_BYTES: usize = 16 * 1024;
/// More than a model can write in one reply. A larger input is not kept and only denied.
const MAX_INPUT_BYTES: usize = 1024 * 1024;
const PART_BYTES: usize = 64 * 1024;
const FIELD_BYTES: usize = 1024;
const FIELD_LIMIT: usize = 32;
const OWN_ANSWER_CHARS: usize = 4096;
/// The start of a waiting message, enough to tell it from the others.
const WAITING_BYTES: usize = 256;
pub(crate) const QUESTION_TOOL: &str = "AskUserQuestion";
/// What the client calls the failure of a turn at a limit of the plan.
const LIMIT_REACHED: &str = "usage_limit_reached";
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
    /// The person took this message back, so it is never sent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    withdrawn: bool,
    /// Only the window that took this message may recover a lost answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    claim: Option<Uuid>,
    /// A committed copy wins even if both files still say queued after a crash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    moved_from: Option<Uuid>,
    /// A reannouncement has its own turn ID and keeps the original letter ID.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mail_id: Option<Uuid>,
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
            withdrawn: false,
            claim: None,
            moved_from: None,
            mail_id: None,
        }
    }

    fn letter(&self) -> Option<Uuid> {
        self.view
            .mail
            .then_some(self.mail_id.unwrap_or(self.view.id))
    }

    fn finish(&mut self, state: State) {
        self.view.state = state;
        self.text = None;
    }

    /// A message the person sent from the composer. Those have an id of version 4; a launch prompt
    /// gets another, whoever wrote it.
    fn of_person(&self) -> bool {
        !self.view.mail && self.from.is_none() && self.view.id.get_version_num() == 4
    }

    /// A letter, or the brief of an agent or of the core. What a start by the person brought is the
    /// person's own.
    fn of_others(&self) -> bool {
        self.view.mail || self.from.is_some()
    }

    /// `/compact` as the person typed it, alone or with words after it. Nothing else goes out as
    /// a command of Claude Code (adapters.md 13.6).
    fn compact(&self) -> Option<String> {
        let words = self.text.as_deref()?.trim().strip_prefix("/compact")?;
        (self.of_person() && (words.is_empty() || words.starts_with(char::is_whitespace)))
            .then(|| format!("/compact {}", words.trim()).trim_end().into())
    }

    /// It went to Claude, whatever became of it there.
    fn began(&self) -> bool {
        self.view.state != State::Queued && !self.withdrawn
    }

    /// A message the person can still take back.
    fn waits(&self) -> bool {
        self.view.state == State::Queued && self.of_person()
    }

    fn active(&self) -> bool {
        matches!(
            self.view.state,
            State::Submitting | State::Running | State::Unknown
        )
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Queue(Vec<Turn>, #[serde(skip)] BTreeMap<PathBuf, Vec<Turn>>);

fn session_id(path: &Path) -> Option<Uuid> {
    if path.extension()? != "json" {
        return None;
    }
    Uuid::parse_str(path.file_stem()?.to_str()?).ok()
}

impl Queue {
    /// Attribution and recovery read only the session they belong to.
    pub(crate) fn load(path: &Path) -> io::Result<Self> {
        match fs::read(path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(cause) if cause.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(cause) => Err(cause),
        }
    }

    /// Only a composer or the role's read-only list needs the other queues.
    /// Keep their waiting rows and withdrawal receipts in memory, never in this file.
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        let mut queue = Self::load(path)?;
        let Some(directory) = path.parent() else {
            return Ok(queue);
        };
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(cause) if cause.kind() == io::ErrorKind::NotFound => return Ok(queue),
            Err(cause) => return Err(cause),
        };
        let mut sources = BTreeSet::new();
        let mut settled = BTreeSet::new();
        for entry in entries {
            let other = entry?.path();
            if other == path || session_id(&other).is_none() {
                continue;
            }
            let Ok(mut older) = Self::load(&other) else {
                tracing::warn!("Skipped an unreadable previous managed dialogue queue");
                continue;
            };
            // A later session may open before cleanup, or the source may be resumed.
            for turn in older.0.iter().filter(|turn| turn.of_person()) {
                if !turn.waits() {
                    settled.insert(turn.view.id);
                }
                if let Some(source) = turn.moved_from {
                    sources.insert((source, turn.view.id));
                }
            }
            older.0.retain(|turn| turn.waits() || turn.claim.is_some());
            if !older.0.is_empty() {
                queue.1.insert(other, older.0);
            }
        }
        for turn in &queue.0 {
            if let Some(source) = turn.moved_from {
                sources.insert((source, turn.view.id));
            }
        }
        let shadowed = |file: &Path, turn: &Turn| {
            turn.waits()
                && (settled.contains(&turn.view.id)
                    || session_id(file)
                        .is_some_and(|session| sources.contains(&(session, turn.view.id))))
        };
        queue.0.retain(|turn| !shadowed(path, turn));
        let mut seen: BTreeSet<_> = queue.0.iter().map(|turn| turn.view.id).collect();
        for (file, turns) in &mut queue.1 {
            turns.retain(|turn| !shadowed(file, turn) && seen.insert(turn.view.id));
        }
        Ok(queue)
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
        self.insert_initial(text, from);
    }

    pub(crate) fn insert_initial(&mut self, text: &str, from: Option<TaskActor>) -> Option<Uuid> {
        // The launch prompt joins the same FIFO as messages from the composer. adehq's own line
        // says what became of the session, so it goes before the messages that still wait.
        if text.trim().is_empty() {
            return None;
        }
        let id = Uuid::now_v7();
        let at = (from == Some(TaskActor::Core))
            .then(|| self.0.iter().position(Turn::waits))
            .flatten()
            .unwrap_or(self.0.len());
        self.0.insert(
            at,
            Turn {
                from,
                ..Turn::new(id, text, false)
            },
        );
        Some(id)
    }

    /// The turns the person did not write, with their letter or sender when one is recorded.
    pub(crate) fn sent_by_others(
        &self,
    ) -> impl Iterator<Item = (Uuid, Option<Uuid>, Option<&TaskActor>)> {
        self.0
            .iter()
            .filter(|turn| turn.view.mail || turn.from.is_some())
            .map(|turn| (turn.view.id, turn.letter(), turn.from.as_ref()))
    }

    /// Whether the last turn that began is known to have ended well.
    pub(crate) fn last_complete(&self) -> bool {
        self.0
            .iter()
            .rev()
            .find(|turn| turn.began())
            .is_some_and(|turn| turn.view.state == State::Complete)
    }

    /// Whether Claude received the turn `id`; `None` when the queue does not have it.
    pub(crate) fn received(&self, id: Uuid, transcript: Option<&Path>) -> Option<bool> {
        let turn = self.0.iter().find(|turn| turn.view.id == id)?;
        Some(match turn.view.state {
            State::Submitting => transcript.is_some_and(|path| recorded(path, id)),
            State::Queued | State::Unknown => false,
            _ => true,
        })
    }

    fn queued(&self) -> usize {
        self.0
            .iter()
            .filter(|turn| turn.view.state == State::Queued)
            .count()
    }

    /// Takes the person's waiting message back. The last one taken back keeps its text, so a
    /// window that the answer did not reach asks for it again.
    pub(crate) fn withdraw(&mut self, id: Uuid) -> Result<ManagedWithdrawnTurn, Failure> {
        let (at, text) = self
            .0
            .iter()
            .enumerate()
            .find(|(_, turn)| {
                turn.view.id == id && (turn.waits() || (turn.withdrawn && turn.claim.is_none()))
            })
            .and_then(|(at, turn)| Some((at, turn.text.clone()?)))
            .ok_or_else(|| conflict("turn_changed"))?;
        for turn in self
            .0
            .iter_mut()
            .filter(|turn| turn.withdrawn && turn.claim.is_none())
        {
            turn.text = None;
        }
        let turn = &mut self.0[at];
        turn.finish(State::Interrupted);
        turn.withdrawn = true;
        turn.text = Some(text.clone());
        Ok(ManagedWithdrawnTurn { id, text })
    }

    fn previous_file(&self, id: Uuid) -> Result<PathBuf, Failure> {
        self.1
            .iter()
            .find(|(_, turns)| turns.iter().any(|turn| turn.view.id == id))
            .map(|(path, _)| path.clone())
            .ok_or_else(|| conflict("turn_changed"))
    }

    fn remove_cached(&mut self, file: &Path, id: Uuid) {
        if let Some(turns) = self.1.get_mut(file) {
            turns.retain(|turn| turn.view.id != id);
        }
    }

    /// A claim survives another window taking a different message and a change
    /// of session. Re-read the source before saving it to preserve its other turns.
    pub(crate) fn take_waiting(
        &mut self,
        paths: &dyn Paths,
        id: Uuid,
        claim: Uuid,
    ) -> Result<ManagedWithdrawnTurn, Failure> {
        if let Some(turn) = self
            .0
            .iter()
            .find(|turn| turn.view.id == id && turn.claim == Some(claim))
        {
            let text = turn.text.clone().ok_or_else(|| conflict("turn_changed"))?;
            return Ok(ManagedWithdrawnTurn { id, text });
        }
        let file = self.previous_file(id)?;
        let mut source = Self::load(&file).map_err(|_| internal())?;
        let turn = source
            .0
            .iter_mut()
            .find(|turn| turn.view.id == id && (turn.waits() || turn.claim == Some(claim)))
            .ok_or_else(|| conflict("turn_changed"))?;
        let text = turn.text.clone().ok_or_else(|| conflict("turn_changed"))?;
        if turn.claim != Some(claim) {
            turn.view.state = State::Interrupted;
            turn.withdrawn = true;
            turn.claim = Some(claim);
            let receipt = turn.clone();
            source.save(paths, &file)?;
            self.remove_cached(&file, id);
            // Keep the path for a retry of this claim.
            self.1.entry(file).or_default().push(receipt);
        }
        Ok(ManagedWithdrawnTurn { id, text })
    }

    pub(crate) fn forget_waiting(&mut self, paths: &dyn Paths, id: Uuid) -> Result<(), Failure> {
        let file = self.previous_file(id)?;
        let mut source = Self::load(&file).map_err(|_| internal())?;
        let turn = source
            .0
            .iter_mut()
            .find(|turn| turn.view.id == id && turn.waits())
            .ok_or_else(|| conflict("turn_changed"))?;
        turn.finish(State::Interrupted);
        turn.withdrawn = true;
        source.save(paths, &file)?;
        self.remove_cached(&file, id);
        Ok(())
    }

    pub(crate) fn view(&self, id: Option<Uuid>, online: bool) -> DialogueTurnResult {
        let mut remaining: usize = 512 * 1024;
        let waiting = self
            .1
            .values()
            .flatten()
            .map(|turn| (turn, true))
            .chain(self.0.iter().map(|turn| (turn, false)))
            .filter(|(turn, _)| turn.waits())
            .map(|(turn, previous)| {
                let text = turn.text.as_deref().unwrap_or_default();
                let shown = start(text, WAITING_BYTES);
                let cut = shown.len() < text.len();
                let full_text = (cut && (text.len() <= remaining || id == Some(turn.view.id)))
                    .then(|| {
                        remaining = remaining.saturating_sub(text.len());
                        text.to_owned()
                    });
                ManagedWaitingTurn {
                    id: turn.view.id,
                    previous,
                    text: shown.into(),
                    cut,
                    full_text,
                }
            })
            .collect();
        DialogueTurnResult {
            online,
            queued: self.queued(),
            waiting,
            current: self
                .0
                .iter()
                .find(|turn| turn.active())
                .or_else(|| self.0.iter().rev().find(|turn| turn.began()))
                .map(|turn| turn.view.clone()),
            submission: id
                .and_then(|id| self.0.iter().find(|turn| turn.view.id == id))
                .map(|turn| turn.view.clone()),
            approval: None,
            input_part: None,
            withdrawn: None,
            hold: None,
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
    stopping_for_mode_switch: bool,
    approvals: VecDeque<Approval>,
    /// The request `permission` last named as waiting.
    named: Option<String>,
    /// The model of the turn that runs, by its `init`.
    model: Option<String>,
    /// The next model observation to record on this generation.
    observed_model: Option<String>,
    /// The turns that an overloaded model refused since the last look.
    overloads: Vec<Overload>,
    /// The reset of the window that the client's last word on the limits calls used up. It does
    /// not repeat that word at the next refusal.
    used_up: Option<i64>,
    /// The refusal of the last turn at that window, until the next look.
    limit: Option<LimitRefusal>,
    /// The person's messages wait until then: the limit refused a turn of this session on this
    /// account, and nothing has gone through since.
    held_until: Option<i64>,
    /// The person has sent this client a message.
    person_wrote: bool,
    /// What others queued waits until a person writes (accounts.md 5.3).
    others_kept: bool,
    admitted_prompt: Option<AdmittedPrompt>,
    /// The launch's own user frame, independent of the payer's admission hold.
    initial: Option<Uuid>,
    initial_delivery: Option<bool>,
}

/// Where the line that tells a recovered role to go on stands (recovery.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GoOn {
    /// The transport is not ready, or a move or a handover holds it.
    Later,
    /// Written to Claude, which has not repeated its id yet.
    Submitted,
    Received,
    /// Not sent, with the reason of the history row.
    Kept(&'static str),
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
    /// What an allow sends back; null for an input over `MAX_INPUT_BYTES`.
    input: Value,
    /// The input's JSON text; only its start for an input over `MAX_INPUT_BYTES`.
    text: String,
    /// The size of the whole JSON text.
    bytes: usize,
    fields: Option<Vec<ManagedApprovalField>>,
    questions: Option<Vec<Question>>,
}

struct Question {
    text: String,
    labels: Vec<String>,
    several: bool,
}

/// The longest start of `text` within `limit` bytes that ends at a whole character.
fn start(text: &str, limit: usize) -> &str {
    &text[..text.floor_char_boundary(limit)]
}

fn invalid(pointer: &str) -> Failure {
    error(
        ErrorCode::InvalidArgument,
        "Invalid managed request",
        false,
        json!({"pointer": pointer}),
    )
}

impl Question {
    /// Claude Code keys the answers by the question's text, so two alike have no answer.
    fn all(input: &Value) -> Option<Vec<Self>> {
        let asked = input["questions"]
            .as_array()
            .filter(|all| !all.is_empty())?;
        let mut questions: Vec<Self> = Vec::with_capacity(asked.len());
        for question in asked {
            let text = question["question"]
                .as_str()
                .filter(|text| !text.trim().is_empty())?;
            if questions.iter().any(|other| other.text == text) {
                return None;
            }
            questions.push(Self {
                text: text.into(),
                labels: question["options"]
                    .as_array()?
                    .iter()
                    .map(|option| {
                        option["label"]
                            .as_str()
                            .filter(|label| !label.trim().is_empty())
                            .map(String::from)
                    })
                    .collect::<Option<Vec<_>>>()?,
                several: question["multiSelect"] == true,
            });
        }
        Some(questions)
    }

    fn answer(&self, given: &ManagedAnswer) -> Option<String> {
        let own = given.own.as_deref().map(str::trim);
        if own.is_some_and(|own| {
            own.is_empty() || own.contains('\0') || own.chars().count() > OWN_ANSWER_CHARS
        }) {
            return None;
        }
        let mut choices = given.choices.clone();
        choices.sort_unstable();
        choices.dedup();
        let said = choices.len() + usize::from(own.is_some());
        if choices.len() != given.choices.len() || said == 0 || (said > 1 && !self.several) {
            return None;
        }
        let mut words = choices
            .iter()
            .map(|&at| self.labels.get(at).map(String::as_str))
            .collect::<Option<Vec<_>>>()?;
        words.extend(own);
        Some(words.join(", "))
    }
}

impl Approval {
    fn new(id: &str, tool: &str, input: &Value) -> Self {
        let mut text = input.to_string();
        let bytes = text.len();
        // The names are in alphabetical order, so a cut text can end before the field that
        // says what the tool will do.
        let fields = input
            .as_object()
            .filter(|_| bytes > SHOWN_BYTES)
            .map(|all| {
                all.iter()
                    .take(FIELD_LIMIT)
                    .map(|(name, value)| {
                        let json;
                        let value = match value {
                            Value::String(value) => value,
                            _ => {
                                json = value.to_string();
                                &json
                            }
                        };
                        ManagedApprovalField {
                            name: start(name, FIELD_BYTES).into(),
                            text: start(value, FIELD_BYTES).into(),
                            bytes: value.len(),
                        }
                    })
                    .collect()
            });
        let kept = bytes <= MAX_INPUT_BYTES;
        if !kept {
            text = start(&text, SHOWN_BYTES).into();
        }
        Self {
            id: id.into(),
            tool: tool.into(),
            input: if kept { input.clone() } else { Value::Null },
            text,
            bytes,
            fields,
            questions: if kept && tool == QUESTION_TOOL {
                Question::all(input)
            } else {
                None
            },
        }
    }

    fn view(&self) -> ManagedApprovalView {
        let whole = self.bytes <= SHOWN_BYTES;
        let question = self.tool == QUESTION_TOOL;
        ManagedApprovalView {
            request_id: self.id.clone(),
            tool: self.tool.clone(),
            input: start(&self.text, SHOWN_BYTES).into(),
            can_allow: whole && !question,
            allow_after: if question {
                self.questions.as_ref().map(|_| ManagedAllowAfter::Answers)
            } else {
                (!whole && self.bytes <= MAX_INPUT_BYTES).then_some(ManagedAllowAfter::Whole)
            },
            input_bytes: Some(self.bytes),
            fields: self.fields.clone(),
        }
    }

    fn part(&self, offset: usize) -> Result<ManagedInputPart, Failure> {
        if self.bytes > MAX_INPUT_BYTES {
            return Err(conflict("approval_too_large"));
        }
        let rest = self
            .text
            .get(offset..)
            .filter(|rest| !rest.is_empty())
            .ok_or_else(|| invalid("/args/action/offset"))?;
        let text = start(rest, PART_BYTES);
        let next = offset + text.len();
        Ok(ManagedInputPart {
            request_id: self.id.clone(),
            offset,
            text: text.into(),
            next: (next < self.bytes).then_some(next),
        })
    }

    /// The input an allow sends back, for a reader that holds `held` bytes of it.
    fn allowed(&self, held: usize, answers: Option<&[ManagedAnswer]>) -> Result<Value, Failure> {
        if self.bytes > MAX_INPUT_BYTES || held != self.bytes {
            return Err(conflict("approval_requires_input"));
        }
        if self.tool != QUESTION_TOOL {
            return match answers {
                None => Ok(self.input.clone()),
                Some(_) => Err(invalid("/args/action/answers")),
            };
        }
        let (Some(questions), Some(answers)) = (&self.questions, answers) else {
            return Err(conflict("approval_requires_input"));
        };
        if questions.len() != answers.len() {
            return Err(invalid("/args/action/answers"));
        }
        let mut said = serde_json::Map::new();
        for (at, (question, given)) in questions.iter().zip(answers).enumerate() {
            let answer = question
                .answer(given)
                .ok_or_else(|| invalid(&format!("/args/action/answers/{at}")))?;
            said.insert(question.text.clone(), answer.into());
        }
        Ok(json!({"questions": self.input["questions"], "answers": said}))
    }
}

struct AdmittedPrompt {
    id: Uuid,
    kept: bool,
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
    /// When the last part of an answer or a tool's result came. 0 before the first.
    heard: Arc<AtomicI64>,
    /// The prompt ID the client's hook gave to the current managed mail turn.
    key_mail_prompt: Option<(String, Uuid)>,
}

impl Runtime {
    pub(crate) fn heard(&self) -> Option<i64> {
        Some(self.heard.load(Ordering::Acquire)).filter(|at| *at > 0)
    }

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
        let heard = Arc::new(AtomicI64::new(0));
        let hears = heard.clone();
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
                // The other types can come again and again while a tool hangs.
                if matches!(
                    frame["type"].as_str(),
                    Some("assistant" | "stream_event" | "user" | "result")
                ) {
                    hears.store(now(), Ordering::Release);
                }
                if matches!(
                    frame["type"].as_str(),
                    Some(
                        "user"
                            | "result"
                            | "system"
                            | "control_request"
                            | "control_response"
                            | "control_cancel_request"
                            | "rate_limit_event"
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
                heard,
                key_mail_prompt: None,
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

    /// The destination is the commit. A lost reply finds the same turn there.
    fn send_waiting(&mut self, id: Uuid) -> Result<(), Failure> {
        if let Some(turn) = self.queue.0.iter().find(|turn| turn.view.id == id) {
            return if turn.of_person() && !turn.withdrawn {
                Ok(())
            } else {
                Err(conflict("turn_changed"))
            };
        }
        if self.queue.queued() >= QUEUE_LIMIT {
            return Err(conflict("turn_queue_unavailable"));
        }
        let file = self.queue.previous_file(id)?;
        let mut source = Queue::load(&file).map_err(|_| internal())?;
        let at = source
            .0
            .iter()
            .position(|turn| turn.view.id == id && turn.waits())
            .ok_or_else(|| conflict("turn_changed"))?;
        let mut turn = source.0.remove(at);
        turn.moved_from = Some(session_id(&file).ok_or_else(internal)?);
        let mut next = self.queue.clone();
        next.remove_cached(&file, id);
        next.0.push(turn);
        self.save(next)?;
        // Cleanup can fail after the commit. The destination then shadows the old row.
        let cleanup = if source.0.is_empty() {
            fs::remove_file(&file).map_err(|_| internal())
        } else {
            source.save(self.paths.as_ref(), &file)
        };
        if cleanup.is_err() {
            tracing::warn!("Could not remove the source row after a managed dialogue transfer");
        }
        Ok(())
    }

    /// A repeated message id only reads the result of the first press.
    pub(crate) fn sends_message(&self, action: &DialogueTurnAction) -> bool {
        match action {
            DialogueTurnAction::Submit { id, .. } | DialogueTurnAction::SendWaiting { id } => {
                !self.queue.0.iter().any(|turn| turn.view.id == *id)
            }
            _ => false,
        }
    }

    pub(crate) fn action(
        &mut self,
        action: &DialogueTurnAction,
    ) -> Result<DialogueTurnResult, Failure> {
        let mut input_part = None;
        let mut withdrawn = None;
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
            DialogueTurnAction::Input { request_id, offset } => {
                input_part = Some(self.asked(request_id)?.part(*offset)?);
                None
            }
            DialogueTurnAction::Decide { request_id, .. }
            | DialogueTurnAction::Allow { request_id, .. } => {
                let approval = self.asked(request_id)?;
                let input = match action {
                    DialogueTurnAction::Allow {
                        input_bytes,
                        answers,
                        ..
                    } => Some(approval.allowed(*input_bytes, answers.as_deref())?),
                    // This reader holds what the status showed.
                    DialogueTurnAction::Decide { allow: true, .. } => {
                        Some(approval.allowed(approval.bytes.min(SHOWN_BYTES), None)?)
                    }
                    _ => None,
                };
                let response = match input {
                    Some(input) => json!({"behavior": "allow", "updatedInput": input}),
                    None => {
                        json!({"behavior": "deny", "message": "The owner denied this action."})
                    }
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
            DialogueTurnAction::Withdraw { id } => {
                let mut next = self.queue.clone();
                let turn = next.withdraw(*id)?;
                self.save(next)?;
                withdrawn = Some(turn);
                None
            }
            DialogueTurnAction::TakeWaiting { id, claim } => {
                withdrawn = Some(self.queue.take_waiting(self.paths.as_ref(), *id, *claim)?);
                None
            }
            DialogueTurnAction::SendWaiting { id } => {
                if !self.transport.ready || self.transport.fault {
                    return Err(conflict("managed_dialogue_offline"));
                }
                self.send_waiting(*id)?;
                Some(*id)
            }
            DialogueTurnAction::ForgetWaiting { .. } => {
                return Err(conflict("managed_dialogue_unavailable"));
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
        view.input_part = input_part;
        view.withdrawn = withdrawn;
        Ok(view)
    }

    /// The request the person sees now, if it is still the one they mean.
    fn asked(&self, request_id: &str) -> Result<&Approval, Failure> {
        self.transport
            .approvals
            .front()
            .filter(|approval| approval.id == request_id && !self.transport.fault)
            .ok_or_else(|| conflict("approval_changed"))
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

    /// The id of the request the owner is asked now, and whether it is a question.
    pub(crate) fn open_request(&self) -> Option<(&str, bool)> {
        let approval = self.transport.approvals.front()?;
        (!self.transport.fault).then_some((approval.id.as_str(), approval.tool == QUESTION_TOOL))
    }

    /// A message waits its turn, or the person's own is with Claude, and nothing uncertain stands
    /// before it. adehq's own turn does not count once it is submitted: it can stay unconfirmed.
    pub(crate) fn addressed(&self) -> bool {
        let any = |state| self.queue.0.iter().any(|turn| turn.view.state == state);
        let sent = self.queue.0.iter().any(|turn| {
            turn.of_person() && matches!(turn.view.state, State::Submitting | State::Running)
        });
        (any(State::Queued) || sent) && !any(State::Unknown)
    }

    /// Whether the latest turn is a message the person sent from the composer.
    pub(crate) fn person_started(&self) -> bool {
        self.queue
            .0
            .iter()
            .rev()
            .find(|turn| turn.began())
            .is_some_and(Turn::of_person)
    }

    pub(crate) fn noticed(&self) -> Vec<String> {
        self.queue
            .0
            .iter()
            .filter_map(|turn| turn.letter().map(|letter| letter.to_string()))
            .collect()
    }

    pub(crate) fn note_key_mail_prompt(&mut self, prompt: Option<&str>, text: Option<&str>) {
        self.key_mail_prompt = prompt
            .filter(|_| text == Some(MAIL_PROMPT))
            .and_then(|prompt| {
                let turn = self.queue.0.iter().rev().find(|turn| turn.began())?;
                (turn.view.mail && (turn.active() || turn.view.state == State::Failed))
                    .then(|| (prompt.to_owned(), turn.view.id))
            });
    }

    pub(crate) fn refused_key_mail(&self, prompt: &str) -> Option<(Uuid, Uuid)> {
        let (bound, id) = self.key_mail_prompt.as_ref()?;
        if bound != prompt {
            return None;
        }
        let turn = self.queue.0.iter().rev().find(|turn| turn.began())?;
        let letter = turn.letter()?;
        (turn.view.id == *id && (turn.active() || turn.view.state == State::Failed))
            .then_some((*id, letter))
    }

    pub(crate) fn retry_letter(&self, refused: Uuid) -> Option<Uuid> {
        let mut turns = self.queue.0.iter();
        let turn =
            turns.find(|turn| turn.view.id == refused && turn.view.state == State::Failed)?;
        let letter = turn.letter()?;
        (!turns.any(|later| later.letter() == Some(letter))).then_some(letter)
    }

    pub(crate) fn idle(&self) -> bool {
        !self.busy() && self.queue.queued() == 0
    }

    /// Whether a turn goes on or is about to begin. A message held at the limit begins none.
    pub(crate) fn busy(&self) -> bool {
        !self.stands() || self.upcoming().is_some()
    }

    /// Whether no turn goes on, so the next one that may begins at once.
    pub(crate) fn stands(&self) -> bool {
        self.transport.ready
            && !self.transport.vendor_busy
            && !self.transport.fault
            && self.transport.approvals.is_empty()
            && !self.queue.0.iter().any(Turn::active)
    }

    /// Whether a turn goes on for certain.
    pub(crate) fn turn_runs(&self) -> bool {
        self.transport.vendor_busy || self.queue.0.iter().any(Turn::active)
    }

    /// The writer has committed the relaunch stop. Keep accepting final frames.
    pub(crate) fn stop_for_mode_switch(&mut self) {
        self.transport.stopping_for_mode_switch = true;
    }

    pub(crate) fn observed_model(&self) -> Option<&str> {
        self.transport.observed_model.as_deref()
    }

    pub(crate) fn model_recorded(&mut self) {
        self.transport.observed_model = None;
    }

    /// The place of the turn that goes out next.
    fn upcoming(&self) -> Option<usize> {
        let held = self.held_until().is_some();
        self.queue.0.iter().position(|turn| {
            let others_kept = match &self.transport.admitted_prompt {
                Some(prompt) if prompt.id == turn.view.id => prompt.kept,
                _ => self.transport.others_kept && turn.of_others(),
            };
            turn.view.state == State::Queued && !(held && turn.waits()) && !others_kept
        })
    }

    /// Whether a turn needs the ordinary payer check before it can go out.
    pub(crate) fn others_wait(&self) -> bool {
        self.queue.0.iter().any(|turn| {
            turn.view.state == State::Queued
                && turn.of_others()
                && self
                    .transport
                    .admitted_prompt
                    .as_ref()
                    .is_none_or(|prompt| prompt.id != turn.view.id)
        })
    }

    pub(crate) fn watch_initial(&mut self, id: Uuid) {
        self.transport.initial = Some(id);
    }

    pub(crate) fn initial_delivery(&self) -> Option<bool> {
        self.transport.initial_delivery
    }

    /// A hook can end the active frame without a result. A queued initial
    /// message still waiting behind another turn does not belong to that hook.
    pub(crate) fn initial_turn_failed(&self) -> Option<bool> {
        self.transport.initial_delivery.or_else(|| {
            self.queue
                .0
                .iter()
                .any(|turn| turn.active() && self.transport.initial == Some(turn.view.id))
                .then_some(false)
        })
    }

    /// This generation's launch already settled the payer for this exact prompt.
    pub(crate) fn admit_initial(&mut self, id: Uuid) {
        self.transport.admitted_prompt = Some(AdmittedPrompt { id, kept: true });
    }

    pub(crate) fn has_admitted_prompt(&self) -> bool {
        self.transport.admitted_prompt.is_some()
    }

    pub(crate) fn keep_admitted_prompt(&mut self, keep: bool) {
        if let Some(prompt) = &mut self.transport.admitted_prompt {
            prompt.kept = keep;
        }
    }

    pub(crate) fn keep_others(&mut self, keep: bool) {
        self.transport.others_kept = keep;
    }

    /// Whether a message of the person's has gone to this client, which runs for one generation.
    pub(crate) fn person_wrote(&self) -> bool {
        self.transport.person_wrote
    }

    /// The reset until which the person's messages wait.
    pub(crate) fn held_until(&self) -> Option<i64> {
        self.transport.held_until.filter(|until| *until > now())
    }

    /// Holds the messages from the start, where the session stood at its limit before.
    pub(crate) fn hold(&mut self, until: Option<i64>) {
        self.transport.held_until = until;
    }

    /// adehq's own line, as the turn `id`: submitted at most once, and only while nothing else
    /// goes on or goes first. `began` says that this generation has had a turn already, `kept`
    /// why the line may not go out at all.
    pub(crate) fn go_on(
        &mut self,
        id: Uuid,
        text: &str,
        state: (bool, bool),
        kept: Option<&'static str>,
    ) -> Result<GoOn, Failure> {
        self.go_on_with(id, text, state, kept, || Ok(()))
    }

    /// The same, with `record` run once the line is certain to go out and before it is saved.
    pub(crate) fn go_on_with(
        &mut self,
        id: Uuid,
        text: &str,
        (held, began): (bool, bool),
        kept: Option<&'static str>,
        record: impl FnOnce() -> Result<(), Failure>,
    ) -> Result<GoOn, Failure> {
        match self.queue.received(id, None) {
            Some(true) => return Ok(GoOn::Received),
            Some(false) => return Ok(GoOn::Submitted),
            None => {}
        }
        if self.transport.fault
            || !self.transport.ready
            || self.transport.stopping_for_mode_switch
            || held
        {
            return Ok(GoOn::Later);
        }
        let any = |state| self.queue.0.iter().any(|turn| turn.view.state == state);
        let reason = if !self.transport.approvals.is_empty() {
            Some("waiting")
        } else if any(State::Unknown) {
            Some("unconfirmed_turn")
        } else if any(State::Queued) {
            Some("person_wrote")
        } else if began || self.transport.vendor_busy || self.queue.0.iter().any(Turn::active) {
            Some(if self.person_started() {
                "person_wrote"
            } else {
                "working"
            })
        } else {
            kept
        };
        if let Some(reason) = reason {
            return Ok(GoOn::Kept(reason));
        }
        record()?;
        let mut next = self.queue.clone();
        next.0.push(Turn {
            from: Some(TaskActor::Core),
            ..Turn::new(id, text, false)
        });
        let last = next.0.len() - 1;
        self.submit(next, last)?;
        Ok(GoOn::Submitted)
    }

    /// Whether Claude has repeated the id of the turn `id`.
    pub(crate) fn received(&self, id: Uuid) -> bool {
        self.queue.received(id, None) == Some(true)
    }

    pub(crate) fn take_overloads(&mut self) -> Vec<Overload> {
        std::mem::take(&mut self.transport.overloads)
    }

    pub(crate) fn take_limit(&mut self) -> Option<LimitRefusal> {
        self.transport.limit.take()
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
            || self.transport.stopping_for_mode_switch
            || held
            || !self.transport.approvals.is_empty()
            || self.queue.0.iter().any(Turn::active)
        {
            return Ok(());
        }
        let mut next = self.queue.clone();
        let at = if self.idle()
            && let Some(id) = mail
        {
            let mut turn = Turn::new(id, MAIL_PROMPT, true);
            if next.0.iter().any(|earlier| earlier.letter() == Some(id)) {
                turn.view.id = Uuid::now_v7();
                turn.mail_id = Some(id);
            }
            next.0.push(turn);
            Some(next.0.len() - 1)
        } else {
            self.upcoming()
        };
        let Some(at) = at else {
            return Ok(());
        };
        self.submit(next, at)
    }

    /// Saves the turn as `submitting` before Claude can read it.
    fn submit(&mut self, mut next: Queue, at: usize) -> Result<(), Failure> {
        let turn = &mut next.0[at];
        let mut message = json!({
            "type": "user",
            "uuid": turn.view.id,
            "session_id": self.session,
            "parent_tool_use_id": null,
            "message": {"role": "user", "content": turn.text}
        });
        // Claude Code reads a composed message as text, whatever it begins with.
        match turn.compact() {
            Some(command) => message["message"]["content"] = command.into(),
            None => message["client_composed"] = true.into(),
        }
        turn.view.state = State::Submitting;
        let of_person = !turn.of_others();
        self.save(next)?;
        self.transport.person_wrote |= of_person;
        if self.send.try_send(message).is_err() {
            self.transport.fault = true;
        } else {
            self.transport.admitted_prompt = None;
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
        // Whoever began the turn: the queue does not know the client's own ones.
        if kind == Some("result")
            && let Some(model) = self.transport.model.take()
            && frame["api_error_status"] == OVERLOADED
        {
            self.transport.overloads.push(Overload {
                model,
                effort: None,
                at: now(),
            });
        }
        match kind {
            Some("system") if frame["subtype"] == "init" => {
                self.transport.model = frame["model"].as_str().map(str::to_owned);
                if frame["session_id"].as_str() == Some(self.session.as_str())
                    && let Some(model) = frame["model"].as_str().and_then(crate::accounts::model_id)
                {
                    self.transport.observed_model = Some(model);
                }
            }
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
            Some("system")
                if frame["subtype"] == "status"
                    && frame["status"] == "compacting"
                    && frame["session_id"] == self.session =>
            {
                // The command is repeated only once the context is compacted.
                let mut next = self.queue.clone();
                if let Some(turn) = next
                    .0
                    .iter_mut()
                    .find(|turn| turn.view.state == State::Submitting && turn.compact().is_some())
                {
                    turn.view.state = State::Running;
                    self.save(next)?;
                }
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
                    self.transport
                        .approvals
                        .push_back(Approval::new(id, tool, &request["input"]));
                } else {
                    self.transport.fault = true;
                }
            }
            Some("rate_limit_event") => {
                self.transport.used_up = used_up_until(&frame["rate_limit_info"]);
                if self.transport.used_up.is_none() {
                    self.transport.held_until = None;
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
                    self.transport.limit = (self.transport.used_up)
                        .filter(|_| {
                            frame["is_error"] == true && frame["api_error"] == LIMIT_REACHED
                        })
                        .map(|resets_at| LimitRefusal {
                            resets_at,
                            at: now(),
                        });
                    let passed = frame["subtype"] == "success" && frame["is_error"] != true;
                    if passed {
                        self.transport.held_until = None;
                    } else if let Some(limit) = &self.transport.limit {
                        self.transport.held_until = Some(limit.resets_at);
                    }
                    turn.finish(if passed {
                        State::Complete
                    } else {
                        State::Failed
                    });
                } else {
                    return Ok(());
                }
                let initial = self.transport.initial == Some(turn.view.id);
                let taken = matches!(turn.view.state, State::Running | State::Complete);
                self.save(next)?;
                if initial {
                    self.transport.initial = None;
                    self.transport.initial_delivery = Some(taken);
                }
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
