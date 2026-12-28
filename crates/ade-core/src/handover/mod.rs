//! Build a handover pack, or inspect the exact bytes of a retained pack.

mod dialogue_part;
mod files;
mod filter;
mod git_part;
mod instructions;
mod preview;

use std::{fmt::Write, io, path::Path, time::Instant};

use uuid::Uuid;

use crate::{
    claude::Generation,
    git::GitRunner,
    store::HandoverSide,
    supervisor::recovery_reason::{FreshAfterBilling, RecoveryLaunch},
    wire::agents::{
        AdapterAgentMode, AdapterHandoverDetailedPart as Detailed,
        AdapterHandoverInstructionsDetail, AdapterHandoverOwnerNoteDetail,
        AdapterHandoverPart as Part, AdapterHandoverPartState as State,
        AdapterHandoverPlainPart as Plain, AdapterHandoverSessionsDetail,
        AdapterHandoverTaskDetail, AdapterHandoverTaskPart,
        AdapterHandoverTaskSource as TaskSource, AdapterHandoverTranscriptDetail,
        AdapterHandoverUnavailable as Unavailable, AdapterRole,
    },
};

pub use files::{FILE_LIMIT, PACK_LIMIT, PackPaths, prune_packs, read_pack, remove_pack};
pub(crate) use files::{read_text, remove_role_packs};
pub(crate) use filter::FILTER_MARKERS;
pub use filter::filter;
pub(crate) use preview::{ConfirmDefault, Snapshot};

use files::{Files, digest};
use git_part::ReadGit;

pub(crate) const NOTE_LIMIT: usize = 24 * 1024;

const SMALL: usize = 2 * 1024;

pub(crate) fn cut_bytes(text: &str, total: u64, limit: usize) -> (String, bool) {
    if total <= limit as u64 && total <= text.len() as u64 {
        return (text.to_owned(), false);
    }
    let mut end = limit.min(text.len());
    loop {
        let marker = format!(
            "[cut by adehq: {} more bytes]",
            total.saturating_sub(end as u64)
        );
        let newline = usize::from(end > 0 && text.as_bytes()[end - 1] != b'\n');
        if end + newline + marker.len() <= limit && text.is_char_boundary(end) {
            let separator = if newline == 1 { "\n" } else { "" };
            return (format!("{}{separator}{marker}", &text[..end]), true);
        }
        if end == 0 {
            return (String::new(), true);
        }
        let mut next = end.min(limit.saturating_sub(marker.len() + 1));
        while !text.is_char_boundary(next) {
            next -= 1;
        }
        end = text[..next]
            .rfind('\n')
            .map_or(next, |line| line + 1)
            .min(end - 1);
    }
}

fn bounded(text: &str, limit: usize) -> (String, State) {
    if text.is_empty() {
        return (String::new(), State::Empty);
    }
    let (text, cut) = cut_bytes(text, text.len() as u64, limit);
    (text, if cut { State::Cut } else { State::Included })
}

/// One source for S3's task record. An unavailable record can fall through to
/// a retained brief, previous pack or first user message.
pub trait RoleTask {
    fn current_for(&self, role_id: &str) -> Result<Option<Task>, Unavailable>;
}

pub struct Task {
    pub title: String,
    pub id: String,
    pub body: String,
    pub other_open: usize,
}

pub trait RoleMessages {
    fn open_for(&self, role_id: &str) -> Result<Vec<String>, Unavailable>;
}

/// The current store has neither a task record nor a mailbox.
pub struct MissingSources;

impl RoleTask for MissingSources {
    fn current_for(&self, _: &str) -> Result<Option<Task>, Unavailable> {
        Err(Unavailable::Unreadable)
    }
}

impl RoleMessages for MissingSources {
    fn open_for(&self, _: &str) -> Result<Vec<String>, Unavailable> {
        Err(Unavailable::NoMailbox)
    }
}

pub struct Build<'a> {
    pub id: Uuid,
    pub at: &'a str,
    pub role: &'a AdapterRole,
    pub mode: AdapterAgentMode,
    pub project_name: &'a str,
    pub root: &'a Path,
    pub home: &'a Path,
    pub default_branch: Option<&'a str>,
    pub from: &'a HandoverSide,
    pub to: &'a HandoverSide,
    pub from_label: Option<&'a str>,
    pub to_label: Option<&'a str>,
    pub from_version: Option<&'a str>,
    pub to_version: Option<&'a str>,
    pub owner_note: Option<&'a str>,
    pub note: Option<&'a str>,
    pub role_brief: Option<&'a str>,
    pub previous_task: Option<&'a str>,
    pub generation: Option<&'a Generation>,
    pub interrupted: bool,
    pub runner: &'a GitRunner,
    pub deadline: Instant,
    pub tasks: &'a dyn RoleTask,
    pub messages: &'a dyn RoleMessages,
}

pub struct Pack {
    pub parts: Vec<Part>,
    files: Files,
    pub prompt: String,
}

impl Pack {
    pub fn files(&self) -> Vec<crate::wire::agents::AdapterHandoverFile> {
        files::wire_files(self.files.clone())
    }

    pub fn sha256(&self) -> String {
        digest(&self.files)
    }

    pub fn bytes(&self) -> u64 {
        self.files.values().map(|text| text.len() as u64).sum()
    }

    /// Publish into the empty directory allocated at admission. A failed write
    /// leaves no partial pack behind.
    pub fn write(&self, paths: &PackPaths) -> io::Result<()> {
        if self.bytes() > PACK_LIMIT as u64
            || self.files.values().any(|text| text.len() > FILE_LIMIT)
        {
            return Err(io::Error::other("pack exceeds its bounds"));
        }
        if let Err(error) = files::write(&paths.pack, &self.files) {
            let _ = remove_pack(&paths.pack);
            return Err(error);
        }
        Ok(())
    }
}

fn plain(file: &str, state: State, bytes: usize) -> Plain {
    Plain {
        state,
        file: file.into(),
        bytes: bytes as u64,
        reason: None,
    }
}

fn detailed<D>(file: &str, state: State, bytes: usize, detail: D) -> Detailed<D> {
    Detailed {
        state,
        file: file.into(),
        bytes: bytes as u64,
        reason: None,
        detail: Some(detail),
    }
}

fn unavailable<D>(file: &str, reason: Unavailable) -> Detailed<D> {
    Detailed {
        state: State::Unavailable,
        file: file.into(),
        bytes: 0,
        reason: Some(reason),
        detail: None,
    }
}

fn save(files: &mut Files, file: &str, text: String, state: State) -> usize {
    let bytes = text.len();
    if matches!(state, State::Included | State::Cut) {
        files.insert(file.into(), text);
    }
    bytes
}

fn heading(text: &mut String, heading: &str, body: &str) {
    if !body.is_empty() {
        let _ = writeln!(text, "\n## {heading}\n\n{body}");
    }
}

impl Build<'_> {
    pub fn pack(&self) -> Pack {
        self.pack_with_notice(None)
    }

    fn pack_with_notice(&self, notice: Option<&str>) -> Pack {
        let mut files = Files::new();
        let mut parts = Vec::new();
        let mut main = String::new();

        let mut header = self.header();
        if let Some(notice) = notice {
            let _ = writeln!(header, "\n{notice}");
        }
        let (header, state) = bounded(&header, SMALL);
        parts.push(Part::Header(plain("handover.md", state, header.len())));
        main.push_str(&header);
        main.push_str("\n\nRead this file first and then the files listed below in order. Check the worktree yourself before making changes.\n");
        let note = self.owner_note.unwrap_or_default();
        let owner: String = note.chars().take(4_000).collect();
        let (owner, state) = bounded(&owner, 16 * 1024);
        parts.push(Part::OwnerNote(detailed(
            "handover.md",
            state,
            owner.len(),
            AdapterHandoverOwnerNoteDetail {
                chars: owner.chars().count() as u32,
            },
        )));
        heading(&mut main, "Owner's note", &owner);
        let (role, state) = bounded(&self.role_text(), SMALL);
        parts.push(Part::Role(plain("handover.md", state, role.len())));
        heading(&mut main, "Role", &role);
        parts.push(Part::Task(self.task(&mut files)));

        let git = ReadGit {
            runner: self.runner,
            root: self.root,
            deadline: self.deadline,
        };
        let mut instruction_notes = String::new();
        let mut instruction_order = Vec::new();
        let instruction_part = match instructions::select(
            &git,
            self.home,
            (self.from.client, self.from_version),
            (self.to.client, self.to_version),
        ) {
            Ok((entries, copies)) => {
                let bytes = copies.values().map(String::len).sum();
                instruction_order.extend(copies.keys().cloned());
                files.extend(copies);
                for entry in &entries {
                    if let Some(reason) = entry.reason {
                        let _ = writeln!(
                            instruction_notes,
                            "- {} ({})",
                            entry.path,
                            instruction_reason(reason)
                        );
                    }
                }
                let state = if entries.iter().any(|entry| {
                    entry.state == crate::wire::agents::AdapterHandoverInstructionState::Cut
                        || entry.reason
                            == Some(
                                crate::wire::agents::AdapterHandoverInstructionReason::OverLimit,
                            )
                }) {
                    State::Cut
                } else if entries.is_empty() {
                    State::Empty
                } else {
                    State::Included
                };
                detailed(
                    "instructions",
                    state,
                    bytes,
                    AdapterHandoverInstructionsDetail { files: entries },
                )
            }
            Err(reason) => unavailable("instructions", reason),
        };
        parts.push(Part::Instructions(instruction_part));
        parts.push(Part::Worktree(
            match git_part::worktree(&git, self.default_branch) {
                Ok((text, detail)) => {
                    let (text, state) = bounded(&text, 16 * 1024);
                    detailed(
                        "worktree.md",
                        state,
                        save(&mut files, "worktree.md", text, state),
                        detail,
                    )
                }
                Err(reason) => unavailable("worktree.md", reason),
            },
        ));
        let (note, mut note_state) = bounded(&filter(self.note.unwrap_or_default()), NOTE_LIMIT);
        if note_state == State::Included
            && note.lines().last().is_some_and(|line| {
                line.strip_prefix("[cut by adehq: ")
                    .and_then(|tail| tail.strip_suffix(" more bytes]"))
                    .is_some_and(|bytes| bytes.parse::<u64>().is_ok())
            })
        {
            note_state = State::Cut;
        }
        parts.push(Part::Note(plain(
            "note.md",
            note_state,
            save(&mut files, "note.md", note, note_state),
        )));
        let transcript = if note_state == State::Empty {
            match self
                .generation
                .ok_or(Unavailable::SessionPending)
                .and_then(|generation| {
                    dialogue_part::excerpt(generation, self.interrupted, self.deadline)
                }) {
                Ok((text, detail, cut)) => {
                    let state = if cut {
                        State::Cut
                    } else if text.is_empty() {
                        State::Empty
                    } else {
                        State::Included
                    };
                    detailed(
                        "transcript.md",
                        state,
                        save(&mut files, "transcript.md", text, state),
                        detail,
                    )
                }
                Err(reason) => unavailable("transcript.md", reason),
            }
        } else {
            detailed(
                "transcript.md",
                State::Empty,
                0,
                AdapterHandoverTranscriptDetail {
                    items: 0,
                    turns: 0,
                    tool_results_left_out: 0,
                },
            )
        };
        parts.push(Part::Transcript(transcript));
        parts.push(Part::Messages(
            match self.messages.open_for(&self.role.id) {
                Ok(messages) => {
                    let open = messages.len() as u64;
                    let included = open.min(20);
                    let text = messages
                        .into_iter()
                        .take(20)
                        .map(|text| {
                            let text = filter(&text);
                            match text.char_indices().nth(2_000) {
                                Some((end, _)) => cut_bytes(&text, text.len() as u64, end).0,
                                None => text,
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    let (text, mut state) = bounded(&text, 16 * 1024);
                    if open > included || text.contains("[cut by adehq: ") {
                        state = State::Cut;
                    }
                    detailed(
                        "messages.md",
                        state,
                        save(&mut files, "messages.md", text, state),
                        crate::wire::agents::AdapterHandoverMessagesDetail { open, included },
                    )
                }
                Err(reason) => unavailable("messages.md", reason),
            },
        ));
        let (sessions, detail) = self.sessions();
        let (sessions, state) = bounded(&sessions, SMALL);
        parts.push(Part::Sessions(detailed(
            "handover.md",
            state,
            sessions.len(),
            detail,
        )));
        heading(&mut main, "Sessions", &sessions);
        main.push_str("\n## Files in reading order\n\n");
        for name in std::iter::once("task.md")
            .chain(instruction_order.iter().map(String::as_str))
            .chain(["worktree.md", "note.md", "transcript.md", "messages.md"])
        {
            if let Some(text) = files.get(name) {
                let _ = writeln!(main, "- {name} ({} bytes)", text.len());
            }
        }
        main.push_str("\n## Context availability\n\n");
        for part in &parts {
            let (name, state, reason) = availability(part);
            match state {
                State::Included => {}
                State::Cut => {
                    let _ = writeln!(main, "- {name} was shortened.");
                }
                State::Empty => {
                    let _ = writeln!(
                        main,
                        "- {name} is empty.{}",
                        if name == "Task" {
                            " Ask the owner what to work on."
                        } else {
                            ""
                        }
                    );
                }
                State::Unavailable => {
                    let _ = writeln!(
                        main,
                        "- {name} is unavailable. {}",
                        reason.map_or("", unavailable_reason)
                    );
                }
            }
        }
        heading(
            &mut main,
            "Instruction files to open separately",
            &instruction_notes,
        );
        files.insert("handover.md".into(), bounded(&main, FILE_LIMIT).0);
        Pack {
            parts,
            files,
            prompt: self.prompt(note_state != State::Empty),
        }
    }

    fn header(&self) -> String {
        format!(
            "# Handover for {}\n\nProject: {}\nWorktree: {}\nFrom: {} ({}, effort {}, account {}, session {})\nTo: {} ({}, effort {}, account {})\nTime: {}\nHandover: {}\n",
            self.role.shown_title(),
            self.project_name,
            self.root.display(),
            wire_name(self.from.client),
            self.from.model.as_deref().unwrap_or("default"),
            self.from.effort.as_deref().unwrap_or("default"),
            self.from_label.unwrap_or("default"),
            self.from.session_id.as_deref().unwrap_or("none"),
            wire_name(self.to.client),
            self.to.model.as_deref().unwrap_or("default"),
            self.to.effort.as_deref().unwrap_or("default"),
            self.to_label.unwrap_or("default"),
            self.at,
            self.id,
        )
    }

    fn role_text(&self) -> String {
        let mut text = format!(
            "Key: {}\nTitle: {}\nAgent mode: {}\n",
            self.role.key,
            self.role.shown_title(),
            wire_name(self.mode)
        );
        if let Some(standing) = self.role.standing {
            let _ = writeln!(
                text,
                "Area: {}\nReason: {}",
                wire_name(standing.area),
                wire_name(standing.reason)
            );
        }
        text
    }

    fn task(&self, files: &mut Files) -> AdapterHandoverTaskPart {
        let mut detail = None;
        let mut reason = None;
        let (source, text) = if let Ok(Some(task)) = self.tasks.current_for(&self.role.id) {
            let title = filter(&task.title);
            let id = filter(&task.id);
            let mut content = format!("# {title}\n\nTask: {id}\n\n{}", filter(&task.body));
            if task.other_open > 0 {
                use std::fmt::Write as _;
                let _ = write!(content, "\n\nOther open tasks: {}\n", task.other_open);
            }
            detail = Some(AdapterHandoverTaskDetail {
                title: Some(title.chars().take(200).collect()),
                task_id: (!id.is_empty()).then(|| id.chars().take(128).collect()),
            });
            (Some(TaskSource::TaskRecord), content)
        } else if let Some(brief) = self.role_brief.filter(|text| !text.is_empty()) {
            (Some(TaskSource::RoleBrief), filter(brief))
        } else if let Some(previous) = self.previous_task.filter(|text| !text.is_empty()) {
            (Some(TaskSource::PreviousPack), filter(previous))
        } else {
            match self
                .generation
                .map(|generation| dialogue_part::first_message(generation, self.deadline))
            {
                Some(Ok(Some(text))) => (Some(TaskSource::FirstMessage), text),
                Some(Err(Unavailable::Timeout)) => {
                    reason = Some(Unavailable::Timeout);
                    (None, String::new())
                }
                _ => (None, String::new()),
            }
        };
        let (text, mut state) = bounded(&text, FILE_LIMIT);
        if reason.is_some() {
            state = State::Unavailable;
        }
        AdapterHandoverTaskPart {
            state,
            file: "task.md".into(),
            bytes: save(files, "task.md", text, state) as u64,
            source,
            reason,
            detail,
        }
    }

    fn sessions(&self) -> (String, AdapterHandoverSessionsDetail) {
        let mut text = String::new();
        if let Some(id) = &self.from.session_id {
            let _ = writeln!(text, "Outgoing: {} {id}", wire_name(self.from.client));
        }
        let earlier = self
            .role
            .history
            .iter()
            .filter_map(|session| {
                session
                    .id
                    .as_deref()
                    .filter(|id| {
                        Some(*id) != self.from.session_id.as_deref()
                            || session.client != self.from.client
                    })
                    .map(|id| (session.client, id))
            })
            .take(4);
        let mut detail = AdapterHandoverSessionsDetail {
            earlier: 0,
            transcript_path: false,
        };
        for (client, id) in earlier {
            detail.earlier += 1;
            let _ = writeln!(text, "Earlier: {} {id}", wire_name(client));
        }
        if self.from.client == self.to.client
            && let Some(path) = self
                .generation
                .and_then(|generation| crate::dialogue::locate(generation).1.ok())
        {
            detail.transcript_path = true;
            let _ = writeln!(
                text,
                "Transcript: {}. Read it only if the pack lacks something.",
                path.display()
            );
        }
        (text, detail)
    }

    fn prompt(&self, has_note: bool) -> String {
        first_prompt(self.role.shown_title(), self.from, self.id, has_note)
    }
}

pub(crate) fn first_prompt(title: &str, from: &HandoverSide, id: Uuid, has_note: bool) -> String {
    successor_prompt(title, from, id, has_note, None)
}

pub(crate) fn successor_prompt(
    title: &str,
    from: &HandoverSide,
    id: Uuid,
    has_note: bool,
    replacement: Option<RecoveryLaunch>,
) -> String {
    let dynamic = |text: &str| bounded(&filter(text).replace(['\r', '\n', '\0'], " "), 192).0;
    let title = dynamic(title);
    let model = dynamic(from.model.as_deref().unwrap_or("default"));
    let client = wire_name(from.client);
    let without_context = matches!(
        replacement.and_then(RecoveryLaunch::billing),
        Some(FreshAfterBilling::WithoutContext)
    );
    let context = if without_context {
        "and "
    } else if has_note {
        "the previous agent's note and "
    } else {
        "the end of the previous conversation and "
    };
    let outcome = replacement
        .and_then(RecoveryLaunch::fresh_words)
        .map_or_else(String::new, |words| format!(" {words}"));
    let introduction = if without_context {
        "The handover summary is in"
    } else {
        "Your context is in"
    };
    filter(&format!(
        "adehq handed the role \"{title}\" in this worktree over to you from {client} ({model}).{outcome} {introduction} .adehq/handover/{id}/handover.md. Read it first, then the files it lists, in its order, before you change anything. It holds the task, the role's instructions, the state of this worktree, {context}messages for the role. Then check the worktree yourself and continue the task. If the task is unclear, ask the owner."
    ))
}

fn wire_name(value: impl serde::Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn availability(part: &Part) -> (&'static str, State, Option<Unavailable>) {
    match part {
        Part::Header(part) => ("Header", part.state, part.reason),
        Part::OwnerNote(part) => ("Owner's note", part.state, part.reason),
        Part::Role(part) => ("Role", part.state, part.reason),
        Part::Task(part) => ("Task", part.state, part.reason),
        Part::Instructions(part) => ("Instructions", part.state, part.reason),
        Part::Worktree(part) => ("Worktree", part.state, part.reason),
        Part::Note(part) => ("Previous agent's note", part.state, part.reason),
        Part::Transcript(part) => ("Conversation excerpt", part.state, part.reason),
        Part::Messages(part) => ("Role messages", part.state, part.reason),
        Part::Sessions(part) => ("Sessions", part.state, part.reason),
    }
}

fn unavailable_reason(reason: Unavailable) -> &'static str {
    match reason {
        Unavailable::SessionPending => "The outgoing session has no confirmed session id yet.",
        Unavailable::SessionUnverified => "The outgoing session could not be verified.",
        Unavailable::UnsupportedClient => "ADE cannot read this client's conversation yet.",
        Unavailable::FileMissing => "The client session file could not be found.",
        Unavailable::NoMailbox => "Role messages are not passed yet.",
        Unavailable::GitFailed => "Git could not read the worktree.",
        Unavailable::Timeout => "The read timed out.",
        Unavailable::FileUnreadable | Unavailable::Unreadable => "The source could not be read.",
    }
}

fn instruction_reason(
    reason: crate::wire::agents::AdapterHandoverInstructionReason,
) -> &'static str {
    use crate::wire::agents::AdapterHandoverInstructionReason::*;
    match reason {
        Personal => "personal file",
        Untracked => "untracked",
        Ignored => "ignored",
        Link => "link",
        OutsideRepository => "outside repository",
        Subfolder => "subfolder",
        OverLimit => "over the size limit",
    }
}

impl RoleTask for crate::supervisor::Service {
    fn current_for(&self, role_id: &str) -> Result<Option<Task>, Unavailable> {
        let store = self.store_handle().ok_or(Unavailable::Unreadable)?;
        let store = store.lock().map_err(|_| Unavailable::Unreadable)?;
        current_task(&store, role_id)
    }
}

fn current_task(store: &crate::store::Store, role_id: &str) -> Result<Option<Task>, Unavailable> {
    let ids = store
        .task_open_for_role(role_id)
        .map_err(|_| Unavailable::Unreadable)?;
    let Some(id) = ids.first() else {
        return Ok(None);
    };
    let row = store
        .task(&crate::wire::tasks::TaskRef::Id {
            task_id: id.clone(),
        })
        .map_err(|_| Unavailable::Unreadable)?
        .ok_or(Unavailable::Unreadable)?;
    Ok(Some(Task {
        id: row.summary.id,
        title: row.summary.title,
        body: row.body,
        other_open: ids.len() - 1,
    }))
}
