//! The line that tells a role ADE brought back to go on with its work, and what decides whether
//! a launch carries it (docs/contracts/recovery.md, going on with the work).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    claude::{Generation, Transcript},
    codex_binding, managed, open_wait,
};
use crate::{
    notifications::Language,
    store::{Episode, Store, StoreError},
    supervisor::Service,
    wire::agents::{AccountClient, AdapterState, RecoveryCause},
};

/// Both texts begin so, and neither client writes these words by itself.
const MARK: &str = "adehq: ";
const UNREAD_DISPATCH: &str = " Read your unread messages with ade mail inbox before continuing.";
const UNREAD_MAIL: &str =
    " Read your unread messages with ade mail inbox and confirm each with ade mail ack <id>.";
const CAUSES: [RecoveryCause; 3] = [
    RecoveryCause::Reboot,
    RecoveryCause::Reset,
    RecoveryCause::Crash,
];
/// The line is the first message of a resumed session, so the record's end holds it while the
/// writer waits for it.
const TAIL: u64 = 1024 * 1024;

/// What the launch chose. It is saved with the launch, before the process exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Choice {
    /// The launch's first message is the line.
    Sent,
    /// A managed dialogue gets it through its queue once the session is proved.
    AfterProof,
    AlreadySent,
    /// An earlier launch carried it, and nothing says whether it arrived.
    Unconfirmed,
    NoTransport,
    NothingOpen,
    Duty,
}

impl Choice {
    /// The reason in the history when the choice is final at the proof.
    pub(crate) fn settled(self) -> Option<&'static str> {
        match self {
            Self::Sent | Self::AfterProof => None,
            Self::AlreadySent => Some("already_sent"),
            Self::Unconfirmed => Some("unconfirmed"),
            Self::NoTransport => Some("no_transport"),
            Self::NothingOpen => Some("nothing_open"),
            Self::Duty => Some("duty"),
        }
    }
}

/// Whether a role with this decision should have gone on and stands (docs/contracts/waiting.md).
pub(crate) fn leaves_standing(reason: &str) -> bool {
    matches!(
        reason,
        "unconfirmed"
            | "already_sent"
            | "no_transport"
            | "unconfirmed_turn"
            | "not_ready"
            | "policy"
            | "account"
    )
}

/// What the core cut as it ended a generation to go on with the session on another account. The
/// launch there tells the agent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Cut {
    /// The limit had cut the last turn, so its work is unfinished.
    pub turn: bool,
    /// A command of the agent's own still ran.
    pub command: bool,
}

impl Cut {
    pub(crate) fn nothing(&self) -> bool {
        *self == Self::default()
    }

    /// The first message on the other account.
    pub(crate) fn launch_line(self) -> Option<String> {
        self.line(Language::English)
    }

    fn line(self, language: Language) -> Option<String> {
        if self.nothing() {
            return None;
        }
        let line = line(RecoveryCause::Reset, language);
        Some(if self.command {
            format!("{line} {}", cut_command(language))
        } else {
            line
        })
    }
}

fn cut_command(language: Language) -> &'static str {
    match language {
        Language::Russian => {
            "При переносе остановлена команда терминала, которая ещё работала: проверь, что она успела сделать, и запусти её снова, если она нужна."
        }
        Language::English => {
            "A command of yours that was still running was stopped by the move: check how far it got, and start it again if you still need it."
        }
    }
}

/// Every text of adehq's own in this language.
fn lines(language: Language) -> impl Iterator<Item = String> {
    let cut = Cut {
        turn: true,
        command: true,
    };
    CAUSES
        .into_iter()
        .map(move |cause| line(cause, language))
        .chain(cut.line(language))
}

/// The line a client receives now. The Russian wording is for reading past records.
pub(crate) fn launch_line(cause: RecoveryCause) -> String {
    line(cause, Language::English)
}

pub(crate) fn line(cause: RecoveryCause, language: Language) -> String {
    match language {
        Language::Russian => format!(
            "{MARK}сессия прервалась и теперь возобновлена. Причина: {}. Перечитай свои правила и продолжай начатую задачу. Если незаконченного не было, скажи об этом и остановись.",
            match cause {
                RecoveryCause::Reset => "лимит",
                RecoveryCause::Reboot => "перезапуск компьютера или adehq",
                RecoveryCause::Crash => "сбой",
            }
        ),
        Language::English => format!(
            "{MARK}the session was interrupted and is now resumed. Cause: {}. Read your rules again and go on with the task you had begun. If nothing was unfinished, say so and stop.",
            match cause {
                RecoveryCause::Reset => "a limit",
                RecoveryCause::Reboot => "a restart of the computer or adehq",
                RecoveryCause::Crash => "a crash",
            }
        ),
    }
}

/// Add the wait instruction to a new launch. Only current lines can use the continuation wording.
pub(crate) fn launch_with_wait(message: &str) -> String {
    let language = Language::English;
    let line = without_mail(message);
    if lines(language).any(|known| known == line) {
        format!("{message} {}", open_wait::addition(language))
    } else {
        open_wait::first_message(message)
    }
}

pub(crate) fn with_unread_dispatch(mut line: String) -> String {
    line.push_str(UNREAD_DISPATCH);
    line
}

pub(crate) fn with_mail(prompt: &str) -> String {
    if let Some(line) = prompt.strip_suffix(UNREAD_DISPATCH) {
        return format!("{line}{UNREAD_MAIL}");
    }
    if prompt.contains("ade mail inbox") {
        return if prompt.contains("ade mail ack") {
            prompt.to_owned()
        } else {
            format!("{prompt}\nConfirm each unread letter with ade mail ack <id>.")
        };
    }
    format!("{prompt}{UNREAD_MAIL}")
}

fn without_mail(message: &str) -> &str {
    message
        .strip_suffix(UNREAD_MAIL)
        .or_else(|| message.strip_suffix(UNREAD_DISPATCH))
        .unwrap_or(message)
}

/// What a recorded message looked like when the client first received it, in either language.
pub(crate) fn with_open_wait(message: &str) -> String {
    let line = without_mail(message);
    let language = [Language::English, Language::Russian]
        .into_iter()
        .find(|language| lines(*language).any(|known| known == line));
    language.map_or_else(
        || open_wait::first_message(message),
        |language| format!("{message} {}", open_wait::addition(language)),
    )
}

/// The client's own record of the session. The binding of a failed attempt can still be pending,
/// so this asks by the episode's session and not by the generation's.
pub(crate) fn record(state: &Generation, session: &str) -> Option<PathBuf> {
    Transcript::find_for(state.binding.client, &state.home, session)
        .ok()
        .flatten()
        .map(|found| found.path)
        .filter(|_| state.profile.current())
}

/// Whether the record holds the line, in either language and with or without the words about the
/// open wait: the person can change the language or the role's set between two launches. `None`
/// when the record cannot tell.
fn holds(
    client: AccountClient,
    path: &Path,
    cause: RecoveryCause,
    since: i64,
    tail: Option<u64>,
) -> Option<bool> {
    let base = [Language::English, Language::Russian].map(|language| line(cause, language));
    let mut texts = base
        .iter()
        .flat_map(|text| [text.clone(), with_open_wait(text)])
        .collect::<Vec<_>>();
    texts.extend(base.iter().map(|text| with_open_wait(&with_mail(text))));
    if cause == RecoveryCause::Reset {
        for text in base.map(with_unread_dispatch) {
            texts.push(with_open_wait(&text));
            texts.push(text);
        }
    }
    crate::dialogue::holds_message(client, path, (MARK, &texts), since, tail).ok()
}

/// The line of a launch that runs now is in the record.
pub(crate) fn arrived(
    client: AccountClient,
    path: &Path,
    cause: RecoveryCause,
    since: i64,
) -> bool {
    holds(client, path, cause, since, Some(TAIL)) == Some(true)
}

/// A generation of the episode, newest first, and whether a limit or a start gate stopped it.
struct Past {
    state: Generation,
    limited: bool,
}

impl Past {
    fn cut_turn_after(&self, sent_at: i64) -> bool {
        if self.limited {
            return false;
        }
        let state = &self.state;
        if state.binding.client == AccountClient::Codex {
            return codex_binding::cut_turn_after(state, sent_at);
        }
        let (prompt, stop) = state.own_turn();
        prompt.is_some_and(|prompt| {
            prompt > sent_at
                && stop.is_none_or(|stop| stop < prompt)
                && state.turn.end.as_ref().is_none_or(|end| end.at < prompt)
        })
    }
}

/// What the store knows of the launches before this one.
pub(crate) struct Before {
    generations: Vec<Past>,
    carried: Option<(u64, i64, bool)>,
}

impl Before {
    pub(crate) fn read(store: &Store, episode: &Episode) -> Result<Self, StoreError> {
        let mut generations = Vec::new();
        for n in (episode.generation..=episode.current_generation).rev() {
            let Some(state) = store.claude_generation(&episode.terminal_id, n)? else {
                continue;
            };
            let limited = state.binding.gate_stop.is_some()
                || store.recovery_mark(&episode.terminal_id, n)?.at_limit
                || (n == episode.generation && episode.cause == RecoveryCause::Reset);
            generations.push(Past { state, limited });
        }
        Ok(Self {
            generations,
            carried: store.carried_line(&episode.role_id, &episode.id)?,
        })
    }

    /// Whether the last turn is known to have ended with no limit standing.
    fn terminal_turn_ended(&self) -> bool {
        for past in &self.generations {
            if past.limited {
                return false;
            }
            let state = &past.state;
            // Two reports handled in one millisecond get the same time, and `ended_in` says which
            // came last: a prompt leaves the client running, a `Stop` leaves it waiting.
            let ended = match state.binding.client {
                AccountClient::Codex => codex_binding::last_turn_done(state),
                _ if state.last_turn().is_some()
                    && !(state.ended_in == Some(AdapterState::WaitingInput)
                        && state.last_stop >= state.last_prompt_submit) =>
                {
                    Some(false)
                }
                // One that saw no turn says nothing of the turn before it. Neither does a turn
                // that the client began itself: the work before it can still stand.
                _ => state.last_own_turn().map(|_| {
                    let (prompt, stop) = state.own_turn();
                    stop >= prompt
                }),
            };
            if let Some(ended) = ended {
                return ended;
            }
        }
        false
    }

    /// A terminal's launch: a delivered line can be followed by another when the generation
    /// that carried it began a turn and that turn was cut away from a limit.
    fn terminal(&self, cause: RecoveryCause, session: &str) -> Choice {
        if self.terminal_turn_ended() {
            return Choice::NothingOpen;
        }
        let Some((generation, at, delivered)) = self.carried else {
            return Choice::Sent;
        };
        let choice = if delivered {
            Choice::AlreadySent
        } else {
            self.launched_with(generation, at, cause, session)
        };
        if choice == Choice::AlreadySent
            && self
                .generations
                .iter()
                .any(|past| past.state.generation == generation && past.cut_turn_after(at))
        {
            Choice::Sent
        } else {
            choice
        }
    }

    /// A terminal's launch of a role that keeps a wait open. When the wait was open at its last
    /// `Stop`, it ended with the process, and without a turn the session would hear nothing. So the
    /// line goes out although the turn had ended: one turn for each restart after an ended turn.
    fn waiting(&self, cause: RecoveryCause, session: &str) -> Choice {
        let choice = self.terminal(cause, session);
        let last = self
            .generations
            .iter()
            .find(|past| past.state.last_stop.is_some())
            .filter(|past| past.state.turn.kept_wait);
        let (Choice::NothingOpen, Some(last)) = (choice, last) else {
            return choice;
        };
        match self.carried {
            // Nothing tells that the turn of this line has ended.
            Some((generation, _, true)) if last.state.generation < generation => {
                Choice::AlreadySent
            }
            Some((generation, at, false)) if last.state.generation < generation => {
                self.launched_with(generation, at, cause, session)
            }
            _ => Choice::Sent,
        }
    }

    /// The choice after a terminal's launch that carried the line at `at`.
    fn launched_with(
        &self,
        generation: u64,
        at: i64,
        cause: RecoveryCause,
        session: &str,
    ) -> Choice {
        let Some(past) = self
            .generations
            .iter()
            .find(|past| past.state.generation == generation)
        else {
            return Choice::Unconfirmed;
        };
        if let Some(delivered) = past.state.ownership_copy_delivery(session) {
            return if delivered {
                Choice::AlreadySent
            } else {
                Choice::Unconfirmed
            };
        }
        if past.state.ownership_delivery_unconfirmed() {
            return Choice::Unconfirmed;
        }
        let held = record(&past.state, session)
            .and_then(|path| holds(past.state.binding.client, &path, cause, at, None));
        match held {
            Some(true) => Choice::AlreadySent,
            Some(false) if !past.state.began_turn() => Choice::Sent,
            _ => Choice::Unconfirmed,
        }
    }

    /// A managed dialogue: its queue outlives the generation and knows its own turns.
    fn managed(&self, service: &Service, episode: &Episode, session: &str) -> Choice {
        // The queue's last turn is of the newest generation that saw one.
        let limited = self
            .generations
            .iter()
            .find(|past| past.limited || past.state.last_turn().is_some())
            .is_some_and(|past| past.limited);
        let paths = service.platform.paths.as_ref();
        let queue = Uuid::parse_str(session).ok().and_then(|session| {
            let path = managed::queue_path(paths, &episode.terminal_id, session);
            managed::Queue::load(&path).ok()
        });
        let (Some(queue), Ok(id)) = (queue, Uuid::parse_str(&episode.id)) else {
            // The launch reads the same queue and reports its trouble.
            return Choice::AfterProof;
        };
        if !limited && queue.last_complete() {
            return Choice::NothingOpen;
        }
        let transcript = self
            .generations
            .first()
            .and_then(|past| record(&past.state, session));
        carried(
            queue.received(id, transcript.as_deref()),
            Choice::AfterProof,
        )
    }

    /// The core stopped with a standing role's line on its way, so nobody wrote down whether it
    /// arrived. A dialogue's queue and the client's record know: a line that is in neither was
    /// never sent.
    pub(crate) fn after_line(
        &self,
        service: &Service,
        episode: &Episode,
        (generation, at, turn): (u64, i64, Option<&str>),
        choice: Choice,
    ) -> Choice {
        let Some((_, session)) = &episode.session else {
            return choice;
        };
        if choice == Choice::Sent {
            return self.launched_with(generation, at, RecoveryCause::Reset, session);
        }
        let (Choice::AfterProof, Some(Ok(turn)), Ok(id)) =
            (choice, turn.map(Uuid::parse_str), Uuid::parse_str(session))
        else {
            return choice;
        };
        let path = managed::queue_path(service.platform.paths.as_ref(), &episode.terminal_id, id);
        let Ok(queue) = managed::Queue::load(&path) else {
            return choice;
        };
        let transcript = self
            .generations
            .first()
            .and_then(|past| record(&past.state, session));
        carried(queue.received(turn, transcript.as_deref()), choice)
    }

    pub(crate) fn choose(
        &self,
        service: &Service,
        episode: &Episode,
        managed: bool,
        duty: bool,
        keeps_wait: bool,
    ) -> Choice {
        let Some((client, session)) = &episode.session else {
            return Choice::NoTransport;
        };
        if duty {
            Choice::Duty
        } else if !matches!(client, AccountClient::ClaudeCode | AccountClient::Codex) {
            Choice::NoTransport
        } else if managed {
            self.managed(service, episode, session)
        } else if keeps_wait {
            self.waiting(episode.cause, session)
        } else {
            self.terminal(episode.cause, session)
        }
    }
}

/// The choice after a line that an earlier launch carried: `received` as the queue has it.
fn carried(received: Option<bool>, choice: Choice) -> Choice {
    match received {
        Some(true) => Choice::AlreadySent,
        Some(false) => Choice::Unconfirmed,
        None => choice,
    }
}

#[cfg(test)]
mod tests {
    use std::{io::Write, time::Duration};

    use ade_platform::fake::{FakeConfig, platform};
    use serde_json::json;

    use super::*;
    use crate::{
        claude::{Confirmation, SessionStartEvidence, StartSource},
        pty::Manager,
        store::EpisodeState,
        supervisor::timestamp,
        wire::agents::{AdapterBinding, AdapterSession, AdapterSessionMode, AdapterVerification},
    };
    use RecoveryCause::{Crash, Reboot, Reset};

    const SESSION: &str = "01a254bc-f780-7009-8009-5eed00000044";
    const AT: i64 = 1_797_000_000_000;

    fn past(client: AccountClient, home: &Path, generation: u64) -> Past {
        let binding = AdapterBinding {
            role_id: "role".into(),
            client,
            session_mode: AdapterSessionMode::Resume,
            model: None,
            effort: None,
            session: AdapterSession {
                client,
                id: Some(SESSION.into()),
                bound_by: None,
                verification: AdapterVerification::Verified,
                resumable: true,
                bound_at: None,
            },
            state: AdapterState::Ended,
            state_since: timestamp(AT),
            idle_confirmed_at: None,
            limit: None,
            last_error: None,
            usage: None,
            notes: vec![],
            gate_stop: None,
            profile: None,
        };
        Past {
            state: Generation::new_unbound(binding, generation, home.into()),
            limited: false,
        }
    }

    /// Writes the client's record of the session with these messages of the person's side.
    fn write_record(client: AccountClient, home: &Path, messages: &[(&str, i64)]) -> PathBuf {
        let (dir, name) = if client == AccountClient::Codex {
            (
                "sessions",
                format!("rollout-2026-12-11T00-00-00-{SESSION}.jsonl"),
            )
        } else {
            ("projects/fixture", format!("{SESSION}.jsonl"))
        };
        std::fs::create_dir_all(home.join(dir)).unwrap();
        let mut text = String::new();
        if client == AccountClient::Codex {
            let meta = json!({"type": "session_meta", "payload": {"id": SESSION}});
            text = format!("{meta}\n");
        }
        for (message, at) in messages {
            let row = if client == AccountClient::Codex {
                json!({"type": "response_item", "timestamp": timestamp(*at), "payload": {
                    "type": "message", "role": "user",
                    "content": [{"type": "input_text", "text": message}]}})
            } else {
                json!({"type": "user", "timestamp": timestamp(*at),
                    "message": {"role": "user", "content": message}})
            };
            text.push_str(&format!("{row}\n"));
        }
        let path = home.join(dir).join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn the_line_names_its_cause_in_the_interface_language() {
        let russian = |cause| line(cause, Language::Russian);
        assert_eq!(
            russian(Reset),
            "adehq: сессия прервалась и теперь возобновлена. Причина: лимит. Перечитай свои правила и продолжай начатую задачу. Если незаконченного не было, скажи об этом и остановись."
        );
        assert!(russian(Reboot).contains("Причина: перезапуск компьютера или adehq."));
        assert!(russian(Crash).contains("Причина: сбой."));
        let english = |cause| line(cause, Language::English);
        assert_eq!(
            english(Reset),
            "adehq: the session was interrupted and is now resumed. Cause: a limit. Read your rules again and go on with the task you had begun. If nothing was unfinished, say so and stop."
        );
        assert!(english(Reboot).contains("Cause: a restart of the computer or adehq."));
        assert!(english(Crash).contains("Cause: a crash."));
    }

    #[test]
    fn a_second_launch_decides_by_what_the_record_holds() {
        for client in [AccountClient::ClaudeCode, AccountClient::Codex] {
            let home = tempfile::tempdir().unwrap();
            let home = home.path();
            let choose = |carried, change: fn(&mut Generation)| {
                let mut second = past(client, home, 2);
                change(&mut second.state);
                Before {
                    generations: vec![second, past(client, home, 1)],
                    carried,
                }
                .terminal(Reboot, SESSION)
            };
            let carried = Some((2, AT, false));
            assert_eq!(choose(None, |_| {}), Choice::Sent, "{client:?}: the first");
            assert_eq!(choose(Some((2, AT, true)), |_| {}), Choice::AlreadySent);
            // No record to read, and a launch the store no longer has: nothing is known.
            assert_eq!(choose(carried, |_| {}), Choice::Unconfirmed, "{client:?}");
            assert_eq!(choose(Some((7, AT, false)), |_| {}), Choice::Unconfirmed);

            // The record is there without it, and the client reported no message.
            let text = line(Reboot, Language::English);
            write_record(client, home, &[("Fix the build", AT + 5)]);
            assert_eq!(choose(carried, |_| {}), Choice::Sent, "{client:?}");
            // The line of an earlier case, and somebody quoting it, are not this one.
            let quoted = format!("Why did you get: {text}");
            write_record(client, home, &[(&text, AT - 1), (&quoted, AT + 5)]);
            assert_eq!(choose(carried, |_| {}), Choice::Sent, "{client:?}");
            // A message was reported, and the record does not say which.
            assert_eq!(
                choose(carried, |state| state.last_prompt_submit = Some(AT + 5)),
                Choice::Unconfirmed,
                "{client:?}"
            );

            // It is there, also when the person has changed the language since.
            let path = write_record(client, home, &[(&text, AT + 5), ("And then?", AT + 9)]);
            assert_eq!(choose(carried, |_| {}), Choice::AlreadySent, "{client:?}");
            write_record(client, home, &[(&line(Reboot, Language::Russian), AT + 5)]);
            assert_eq!(choose(carried, |_| {}), Choice::AlreadySent, "{client:?}");
            // The write of the line itself was cut off, after its mark or before it.
            let earlier = write_record(client, home, &[("Fix the build", AT + 5)]);
            let kept = std::fs::read(&earlier).unwrap().len();
            write_record(client, home, &[("Fix the build", AT + 5), (&text, AT + 7)]);
            let whole = std::fs::read(&path).unwrap();
            let mark = whole
                .windows(MARK.len())
                .position(|part| part == MARK.as_bytes());
            for end in [whole.len() - 20, mark.unwrap(), kept + 1] {
                std::fs::write(&path, &whole[..end]).unwrap();
                assert_eq!(
                    choose(carried, |_| {}),
                    Choice::Unconfirmed,
                    "{client:?} cut at {end}"
                );
                assert!(!arrived(client, &path, Reboot, AT), "{client:?}");
            }
            // A running launch finds the whole line while the client writes a later row.
            let mut growing = whole;
            growing.extend_from_slice(b"{\"type\":\"assis");
            std::fs::write(&path, &growing).unwrap();
            assert!(arrived(client, &path, Reboot, AT), "{client:?}");
            assert_eq!(choose(carried, |_| {}), Choice::AlreadySent, "{client:?}");
        }
    }

    #[test]
    fn a_turn_cut_at_its_limit_does_not_get_another_continuation() {
        let home = tempfile::tempdir().unwrap();
        let mut carrying = past(AccountClient::ClaudeCode, home.path(), 2);
        carrying.state.last_prompt_submit = Some(AT + 5);
        let mut before = Before {
            generations: vec![carrying, past(AccountClient::ClaudeCode, home.path(), 1)],
            carried: Some((2, AT, true)),
        };
        assert_eq!(before.terminal(Reboot, SESSION), Choice::Sent);
        before.generations[0].limited = true;
        assert_eq!(before.terminal(Reboot, SESSION), Choice::AlreadySent);
    }

    fn launch_with_unrecorded_delivery(client: AccountClient, home: &Path) -> Before {
        let mut carrying = past(client, home, 2);
        carrying.state.binding.state_since = timestamp(AT + 20);
        Before {
            generations: vec![carrying, past(client, home, 1)],
            carried: Some((2, AT, false)),
        }
    }

    fn report_launch_prompt(past: &mut Past, at: i64) {
        let state = &mut past.state;
        state.ended_in = Some(AdapterState::Running);
        match state.binding.client {
            AccountClient::ClaudeCode => state.last_prompt_submit = Some(at),
            AccountClient::Codex => {
                state.binding.session.bound_at = Some(Some(timestamp(AT - 1)));
                state.confirmation = Some(Confirmation::Confirmed(SessionStartEvidence {
                    generation: state.generation,
                    source: StartSource::Resume,
                    session_id: SESSION.into(),
                    transcript_path: None,
                }));
            }
            client => panic!("unexpected client {client:?}"),
        }
    }

    fn write_codex_turn(path: &Path, at: i64, kind: &str) {
        let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
        let row = json!({"type": "event_msg", "timestamp": timestamp(at), "payload": {
            "type": kind, "turn_id": "continuation"
        }});
        writeln!(file, "{row}").unwrap();
    }

    fn assert_a_cut_launch_with_delivery_in_the_record_resends(client: AccountClient) {
        let home = tempfile::tempdir().unwrap();
        let mut before = launch_with_unrecorded_delivery(client, home.path());
        let text = line(Reboot, Language::English);
        let path = write_record(client, home.path(), &[(&text, AT + 2)]);
        report_launch_prompt(&mut before.generations[0], AT + 5);
        if client == AccountClient::Codex {
            write_codex_turn(&path, AT + 5, "task_started");
        }
        assert_eq!(before.terminal(Reboot, SESSION), Choice::Sent);
    }

    #[test]
    fn a_cut_claude_launch_with_delivery_in_the_record_resends() {
        assert_a_cut_launch_with_delivery_in_the_record_resends(AccountClient::ClaudeCode);
    }

    #[test]
    fn a_cut_codex_launch_with_delivery_in_the_record_resends() {
        assert_a_cut_launch_with_delivery_in_the_record_resends(AccountClient::Codex);
    }

    #[test]
    fn delivery_in_the_record_respects_no_turn_the_limit_and_a_done_turn() {
        for client in [AccountClient::ClaudeCode, AccountClient::Codex] {
            let home = tempfile::tempdir().unwrap();
            let mut before = launch_with_unrecorded_delivery(client, home.path());
            let text = line(Reboot, Language::English);
            let path = write_record(client, home.path(), &[(&text, AT + 2)]);
            assert_eq!(
                before.terminal(Reboot, SESSION),
                Choice::AlreadySent,
                "{client:?} has no turn"
            );

            let carrying = &mut before.generations[0];
            report_launch_prompt(carrying, AT + 5);
            carrying.limited = true;
            carrying.state.ended_in = Some(AdapterState::AtLimit);
            if client == AccountClient::Codex {
                write_codex_turn(&path, AT + 5, "task_started");
            }
            assert_eq!(
                before.terminal(Reboot, SESSION),
                Choice::AlreadySent,
                "{client:?} reached its limit"
            );

            let carrying = &mut before.generations[0];
            carrying.limited = false;
            carrying.state.ended_in = Some(AdapterState::WaitingInput);
            if client == AccountClient::Codex {
                write_codex_turn(&path, AT + 10, "task_complete");
            } else {
                carrying.state.last_stop = Some(AT + 10);
            }
            assert_eq!(
                before.terminal(Reboot, SESSION),
                Choice::NothingOpen,
                "{client:?} completed the turn"
            );
        }
    }

    #[test]
    fn a_reported_turn_with_missing_or_torn_delivery_stays_unconfirmed() {
        for client in [AccountClient::ClaudeCode, AccountClient::Codex] {
            let home = tempfile::tempdir().unwrap();
            let text = line(Reboot, Language::English);
            for turn_at in [AT, AT + 5] {
                let mut before = launch_with_unrecorded_delivery(client, home.path());
                report_launch_prompt(&mut before.generations[0], turn_at);
                let path = write_record(
                    client,
                    home.path(),
                    &[("Fix the build", AT + 3), (&text, AT + 7)],
                );
                let whole = std::fs::read(&path).unwrap();
                let kept = whole[..whole.len() - 1]
                    .iter()
                    .rposition(|byte| *byte == b'\n')
                    .unwrap()
                    + 1;
                std::fs::write(&path, &whole[..kept]).unwrap();
                if client == AccountClient::Codex {
                    write_codex_turn(&path, turn_at, "task_started");
                }
                assert_eq!(before.generations[0].cut_turn_after(AT), turn_at > AT);
                assert_eq!(
                    before.terminal(Reboot, SESSION),
                    Choice::Unconfirmed,
                    "{client:?}, turn at {turn_at}, missing line"
                );

                let mut file = std::fs::OpenOptions::new()
                    .append(true)
                    .open(&path)
                    .unwrap();
                file.write_all(&whole[kept..whole.len() - 20]).unwrap();
                drop(file);
                assert_eq!(
                    before.terminal(Reboot, SESSION),
                    Choice::Unconfirmed,
                    "{client:?}, turn at {turn_at}, torn line"
                );
            }
        }
    }

    #[test]
    fn a_standing_roles_line_proved_by_the_record_stays_already_sent() {
        let scratch = tempfile::tempdir().unwrap();
        let (platform, _) = platform(FakeConfig::new(scratch.path())).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let root = platform.paths.canonicalize(scratch.path()).unwrap();
        let service = Service::new(
            platform,
            guard,
            root,
            crate::ipc::default_limits(),
            Manager::new(2_097_152, 1000, Duration::from_secs(3)),
        )
        .unwrap();
        for client in [AccountClient::ClaudeCode, AccountClient::Codex] {
            let home = tempfile::tempdir().unwrap();
            let mut before = launch_with_unrecorded_delivery(client, home.path());
            let text = line(Reset, Language::English);
            let path = write_record(client, home.path(), &[(&text, AT + 2)]);
            report_launch_prompt(&mut before.generations[0], AT + 5);
            if client == AccountClient::Codex {
                write_codex_turn(&path, AT + 5, "task_started");
            }
            let episode = Episode {
                id: "episode".into(),
                project_id: "project".into(),
                role_id: "role".into(),
                terminal_id: "terminal".into(),
                generation: 1,
                current_generation: 2,
                cause: Reset,
                state: EpisodeState::Watching,
                revision: 0,
                attempts: 1,
                session: Some((client, SESSION.into())),
                account_id: None,
                wait_reason: None,
                wait_due_at: None,
                wait_started_at: None,
                probe: 0,
                checked_at: None,
                due_at: None,
                deadline_at: AT + 100,
                op_id: None,
                target_generation: None,
                confirmed_at: Some(AT + 5),
                reason: None,
                mail_id: None,
                notice_id: None,
                notified_at: None,
                opened_at: AT - 10,
                closed_at: None,
            };
            assert_eq!(
                before.after_line(&service, &episode, (2, AT, None), Choice::Sent),
                Choice::AlreadySent,
                "{client:?}"
            );
        }
    }

    #[test]
    fn a_reported_codex_start_says_that_a_message_arrived() {
        let home = tempfile::tempdir().unwrap();
        write_record(AccountClient::Codex, home.path(), &[]);
        let mut second = past(AccountClient::Codex, home.path(), 2);
        second.state.confirmation = Some(Confirmation::Confirmed(SessionStartEvidence {
            generation: 2,
            source: StartSource::Resume,
            session_id: SESSION.into(),
            transcript_path: None,
        }));
        let before = Before {
            generations: vec![second],
            carried: Some((2, AT, false)),
        };
        assert_eq!(before.terminal(Reboot, SESSION), Choice::Unconfirmed);
    }

    #[test]
    fn a_turn_is_over_only_when_its_end_is_known_and_no_limit_stood() {
        let home = tempfile::tempdir().unwrap();
        type Turn = (Option<i64>, Option<i64>, AdapterState);
        let ended = |turns: &[Turn], limited: bool| {
            let mut generations: Vec<Past> = turns
                .iter()
                .map(|(submit, stop, ended_in)| {
                    let mut one = past(AccountClient::ClaudeCode, home.path(), 1);
                    one.state.last_prompt_submit = *submit;
                    one.state.last_stop = *stop;
                    one.state.ended_in = Some(*ended_in);
                    one
                })
                .collect();
            generations[0].limited = limited;
            Before {
                generations,
                carried: None,
            }
            .terminal_turn_ended()
        };
        use AdapterState::{Running, WaitingApproval, WaitingInput};
        let over = (Some(AT), Some(AT + 1), WaitingInput);
        let quiet = (None, None, WaitingInput);
        assert!(ended(&[over], false));
        assert!(!ended(&[over], true), "a limit cut the work");
        assert!(!ended(&[quiet], false), "nothing is known");
        assert!(!ended(&[(Some(AT + 1), Some(AT), WaitingInput)], false));
        assert!(!ended(&[(Some(AT), None, Running)], false));
        // A request that was open is not the end of a turn.
        assert!(!ended(&[(Some(AT), Some(AT + 1), WaitingApproval)], false));
        // An attempt that saw no turn leaves the word to the one before it.
        assert!(ended(&[quiet, over], false));
        assert!(!ended(&[quiet, (Some(AT), None, Running)], false));
    }

    #[test]
    fn a_turn_the_client_began_does_not_close_the_work_before_it() {
        let home = tempfile::tempdir().unwrap();
        type Turn = (Option<i64>, Option<i64>);
        let after = |own: Turn, notice: Turn| {
            let mut one = past(AccountClient::ClaudeCode, home.path(), 2);
            one.state.before_notice = Some(own);
            (one.state.last_prompt_submit, one.state.last_stop) = notice;
            one.state.ended_in = Some(AdapterState::WaitingInput);
            one
        };
        let ended = |generations| {
            Before {
                generations,
                carried: None,
            }
            .terminal_turn_ended()
        };
        let whole = (Some(AT + 5), Some(AT + 6));
        let done = (Some(AT), Some(AT + 1));
        assert!(ended(vec![after(done, whole)]));
        // The person's turn ended with an error, or was stopped.
        assert!(!ended(vec![after((Some(AT), None), whole)]));
        // The notice's own turn was cut.
        assert!(!ended(vec![after(done, (Some(AT + 5), Some(AT + 1)))]));
        // A limit cut the work, and the generation brought back after it saw only a notice.
        let mut limited = past(AccountClient::ClaudeCode, home.path(), 1);
        limited.limited = true;
        assert!(!ended(vec![after((None, None), whole), limited]));
    }

    /// Event: the core handles the prompt and the `Stop` of a turn, or a `Stop` and the next
    /// prompt, in one millisecond.
    #[test]
    fn equal_times_of_a_prompt_and_a_stop_go_by_what_the_client_did_last() {
        let home = tempfile::tempdir().unwrap();
        type Turn = (Option<i64>, Option<i64>);
        let ended = |last: Turn, own: Option<Turn>, ended_in| {
            let mut one = past(AccountClient::ClaudeCode, home.path(), 1);
            (one.state.last_prompt_submit, one.state.last_stop) = last;
            one.state.before_notice = own;
            one.state.ended_in = Some(ended_in);
            Before {
                generations: vec![one],
                carried: None,
            }
            .terminal_turn_ended()
        };
        use AdapterState::{Running, WaitingInput};
        let equal = (Some(AT), Some(AT));
        assert!(ended(equal, None, WaitingInput), "the stop came last");
        assert!(!ended(equal, None, Running), "the prompt came last");
        // The same for a turn that the client began itself, and for the person's before it.
        let notice = (Some(AT + 5), Some(AT + 5));
        let done = (Some(AT), Some(AT + 1));
        assert!(ended(notice, Some(done), WaitingInput));
        assert!(!ended(notice, Some(done), Running));
        assert!(ended(
            (Some(AT + 5), Some(AT + 6)),
            Some(equal),
            WaitingInput
        ));
    }

    /// Codex keeps one rollout for the session, whichever generation wrote to it.
    #[test]
    fn an_end_of_an_earlier_codex_generation_leaves_the_work_open() {
        let home = tempfile::tempdir().unwrap();
        let home = home.path();
        let path = write_record(AccountClient::Codex, home, &[("Fix the build", AT + 5)]);
        let ends = |at: i64| {
            let row = json!({"type": "event_msg", "timestamp": timestamp(at),
                "payload": {"type": "task_complete"}});
            let mut record = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            std::io::Write::write_all(&mut record, format!("{row}\n").as_bytes()).unwrap();
        };
        ends(AT + 10);
        // Stopped at a ceiling once its turn had ended.
        let stopped = || {
            let mut one = past(AccountClient::Codex, home, 1);
            one.state.binding.session.bound_at = Some(Some(timestamp(AT)));
            one.limited = true;
            one
        };
        // Brought back and ended again before any turn: Codex had reported the session, or not
        // even that.
        let resumed = |reported: bool| {
            let mut one = past(AccountClient::Codex, home, 2);
            if reported {
                one.state.binding.session.bound_at = Some(Some(timestamp(AT + 100)));
                one.state.confirmation = Some(Confirmation::Confirmed(SessionStartEvidence {
                    generation: 2,
                    source: StartSource::Resume,
                    session_id: SESSION.into(),
                    transcript_path: None,
                }));
            } else {
                one.state.binding.session.verification = AdapterVerification::Pending;
            }
            one
        };
        let choose = |generations, carried| {
            Before {
                generations,
                carried,
            }
            .terminal(Reset, SESSION)
        };
        // A retry in the same episode, whose line went out with generation 2.
        let carried = Some((2, AT + 90, false));
        let retry = |reported| choose(vec![resumed(reported), stopped()], carried);
        assert_eq!(retry(false), Choice::Sent);
        assert_eq!(retry(true), Choice::Unconfirmed, "a wait of the person");
        // An episode of its own that begins with the resumed generation.
        assert_eq!(choose(vec![resumed(false)], None), Choice::Sent);
        assert_eq!(choose(vec![resumed(true)], None), Choice::Sent);
        // Without the ceiling, the end of generation 1 still counts while 2 saw no turn.
        let mut free = stopped();
        free.limited = false;
        assert_eq!(
            choose(vec![resumed(false), free], None),
            Choice::NothingOpen
        );
        // Its own end counts.
        ends(AT + 200);
        assert_eq!(choose(vec![resumed(true)], None), Choice::NothingOpen);
    }
}
