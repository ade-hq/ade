//! What a role's tab waits for the person with (docs/contracts/waiting.md). One rule, read again
//! each time and stored nowhere: the notices follow it, and so does what the window lists.

use std::collections::BTreeSet;

use crate::{
    claude::{CarriedLimit, Generation},
    store::{Store, StoreError},
    supervisor::timestamp,
    wire::{
        accounts::{AccountClient, PaidElsewhere, parse_limit_timestamp},
        agents::{
            AdapterAgentMode, AdapterBinding, AdapterNote, AdapterSessionMode, AdapterState,
            AdapterVerification, RecoveryCause,
        },
        control::ControlSet,
        tasks::{TaskMail, TaskNoticeEvent},
        terminals::{LettersHeld, RestartObstacle, State, WaitReason, Waits},
    },
};

/// Several agents starting at once on a busy machine report late.
const START_BOUND: i64 = 60_000;
/// Codex reports nothing before its first turn, and its screen moves all through a turn. So a
/// start with a first message that has drawn nothing for this long stands at a question.
const SILENT_START_BOUND: i64 = 300_000;
/// ADE tries its own move first where the project asks for it.
pub(crate) const OWN_MOVE_BOUND: i64 = 60_000;
/// Claude Code often goes on by itself at the reset.
const RESUME_BOUND: i64 = 60_000;
/// How long after a reset the core may take to prove it and to look whether the agent stands. No
/// limit begins to wait meanwhile, so one reset gives one notice.
pub(crate) const DECIDE_BOUND: i64 = 600_000;
/// The core reads the account as soon as the limit is reached, and then knows the reset.
const FIRST_READING_BOUND: i64 = 60_000;

/// What the terminal shows beside the stored state: the permission request that is open now, where
/// the state alone cannot tell it from the one before, and a start that stands still.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Asked {
    /// The id that a managed dialogue or OpenCode has for its request.
    pub request: Option<String>,
    /// The request is Claude Code's question tool or a form of OpenCode.
    pub question: bool,
    /// When a raw terminal asked again after the person had answered there.
    pub again_at: Option<i64>,
    /// For how many milliseconds a terminal with no turn yet has shown nothing.
    pub silent: Option<i64>,
    /// The person sent a message to this generation.
    pub addressed: bool,
    /// The reset of the limit it stands at, once the core knows one.
    pub reset: Option<Reset>,
    /// Why the core did not restart it after that reset.
    pub obstacle: Option<RestartObstacle>,
    /// What pays there in place of the plan, where that was why.
    pub paid_elsewhere: Option<PaidElsewhere>,
    /// No announced reset is over: the account's own answer showed room.
    pub by_room: bool,
    /// The earlier generation that came to this limit, when the session was resumed at it.
    pub limit_of: Option<u64>,
    /// The start of the state in which it stands idle with mail and nothing wakes it.
    pub unwoken: Option<i64>,
    /// What pays there in place of the plan, where that is why the core does not wake it.
    pub letters_kept: Option<PaidElsewhere>,
    /// Another payer came during the work, so adehq begins no turn there until a person allows it.
    pub payer_changed: Option<LettersHeld>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Reset {
    pub at: i64,
    /// The reset is proved, and the core does not make the agent go on.
    pub stands: bool,
    /// The person has written to it since.
    pub written: bool,
}

pub(crate) struct Tab<'a> {
    pub id: &'a str,
    pub project: Option<&'a str>,
    pub state: State,
    pub generation: u64,
    pub binding: &'a AdapterBinding,
    /// The launch carried the first message.
    pub prompted: bool,
    pub asked: Asked,
}

/// What the store knows beside the tab itself.
#[derive(Default)]
struct Moves {
    /// The id and the time of a move that was refused and still stands.
    blocked: Option<(String, String)>,
    running: bool,
    automatic: bool,
}

/// Delay a limit notice when the saved plan's prompt handler will classify the stop.
pub(crate) fn can_try_move(
    store: &Store,
    project: &str,
    terminal: &str,
    generation: u64,
) -> Result<bool, StoreError> {
    let bound = store.claude_account(terminal, generation)?.is_some();
    Ok(bound && store.moves_from_limit_prompt(project)?)
}

/// Whether the role's recovery waits for a person or a hold, or gave up on a person at this
/// generation.
fn left_to_a_person(store: &Store, role: &str, generation: u64) -> Result<bool, StoreError> {
    let episode = match store.open_episode(role)? {
        Some(open) => Some(open),
        None => store
            .last_episode(role)?
            .filter(|last| last.current_generation == generation),
    };
    Ok(episode.is_some_and(|episode| episode.says_its_own_wait()))
}

pub(crate) fn read(store: &Store, tab: &Tab, now: i64) -> Result<Option<Waits>, StoreError> {
    Ok(read_with_mail(store, tab, now, None)?.map(|reading| reading.wait))
}

pub(crate) struct Reading {
    pub(crate) wait: Waits,
    pub(crate) queued: Vec<TaskMail>,
    pub(crate) immediate_undated_notice: Option<(String, CarriedLimit)>,
}

impl From<Waits> for Reading {
    fn from(wait: Waits) -> Self {
        Self {
            wait,
            queued: Vec::new(),
            immediate_undated_notice: None,
        }
    }
}

pub(crate) fn read_with_mail(
    store: &Store,
    tab: &Tab,
    now: i64,
    adapter: Option<&Generation>,
) -> Result<Option<Reading>, StoreError> {
    // The one wait of a tab that does not run: the person has to start it, and nobody else heard.
    if matches!(tab.state, State::Exited | State::Lost)
        && let Some(said) = store.try_failed(&tab.binding.role_id, tab.generation)?
        && said.unheard
        && store.recovery_mark(tab.id, tab.generation)?.stop.is_none()
        && !left_to_a_person(store, &tab.binding.role_id, tab.generation)?
    {
        return Ok(Some(
            Waits {
                id: format!("try_failed:{}", tab.generation),
                reason: WaitReason::TryFailed,
                since: timestamp(said.at),
                obstacle: None,
                paid_elsewhere: None,
                by_room: false,
            }
            .into(),
        ));
    }
    let moves = Moves {
        blocked: store
            .active_move_block(tab.id)?
            .map(|block| (block.block_id, block.created_at)),
        running: store.running_move(&tab.binding.role_id)?.is_some(),
        automatic: match tab.project {
            Some(project) if tab.binding.state == AdapterState::AtLimit => {
                can_try_move(store, project, tab.id, tab.generation)?
            }
            _ => false,
        },
    };
    let mut wait = rule(tab, &moves, now);
    if wait
        .as_ref()
        .is_some_and(|wait| wait.reason == WaitReason::Limit)
        && line_bound(tab).is_some_and(|bound| now < bound)
        && store
            .recovery_policy(&tab.binding.role_id)?
            .is_some_and(|policy| policy.writes_after(RecoveryCause::Reset))
    {
        wait = None;
    }
    if moves.running
        || wait
            .as_ref()
            .is_some_and(|wait| wait.reason != WaitReason::Limit)
    {
        return Ok(wait.map(Reading::from));
    }
    if tab.state == State::Running
        && let Some(wait) =
            adapter.and_then(|adapter| crate::pty::key_sign_in::wait(store, adapter))
    {
        return Ok(Some(wait.into()));
    }
    if let Some((account, limit)) = store.undated_limit(tab.id, tab.generation)? {
        // Keep the ordinary rule for when a limit calls for a person, including Claude's
        // idle confirmation and the time a project gives its own move.
        let immediate = wait.is_some()
            && if let Some(project) = tab.project {
                store.agent_mode(project)? == Some(AdapterAgentMode::Single)
                    || tab.binding.notes.contains(&AdapterNote::ManagedDialogue)
                    || store
                        .role(&tab.binding.role_id)?
                        .and_then(|role| role.control)
                        .is_some_and(|control| {
                            matches!(control.set, ControlSet::Pm | ControlSet::Lead)
                        })
            } else {
                false
            };
        if immediate || store.undated_stop_handed_off(&account, tab.id, &limit)? {
            let has_reader = store
                .account(&account)?
                .is_some_and(|record| record.reads_undated_limits());
            let kind = if has_reader { "" } else { "manual:" };
            return Ok(Some(Reading {
                wait: Waits {
                    id: format!(
                        "{UNDATED_LIMIT_WAIT}{kind}{}:{}",
                        limit.generation, limit.since
                    ),
                    reason: WaitReason::Limit,
                    since: timestamp(limit.since),
                    obstacle: None,
                    paid_elsewhere: None,
                    by_room: false,
                },
                queued: Vec::new(),
                immediate_undated_notice: immediate.then_some((account, limit)),
            }));
        }
        // Until the limit has a row of its own, a known other payer keeps the one it has: the person
        // owes that decision. The silence of a client is no such decision.
        let payer = payer_changed(tab).filter(|wait| wait.paid_elsewhere.is_some());
        return Ok(payer.map(Reading::from));
    }
    match resumed_idle(store, tab)?.or(wait) {
        Some(wait) => Ok(Some(wait.into())),
        // It says why a letter waits too, so nothing is said twice.
        None => match payer_changed(tab) {
            Some(wait) => Ok(Some(wait.into())),
            None => unread(store, tab, adapter),
        },
    }
}

/// The wait belongs to the change and not to a letter: the next letter is no news.
fn payer_changed(tab: &Tab) -> Option<Waits> {
    let changed = tab.asked.payer_changed.as_ref();
    changed
        .filter(|_| tab.state == State::Running)
        .map(|changed| Waits {
            id: changed.id.clone(),
            reason: WaitReason::PayerChanged,
            since: changed.since.clone(),
            obstacle: None,
            paid_elsewhere: changed.paid_elsewhere.clone(),
            by_room: false,
        })
}

/// Strictness mail alone never calls somebody to a worker or reviewer.
pub(crate) fn unread_letters(store: &Store, role: &str) -> Result<Vec<TaskMail>, StoreError> {
    let mut letters = store.role_queued_mail(role)?;
    if letters.iter().any(strictness_letter)
        && store
            .role(role)?
            .and_then(|role| role.control)
            .is_some_and(|control| matches!(control.set, ControlSet::Worker | ControlSet::Reviewer))
    {
        letters.retain(|letter| !strictness_letter(letter));
    }
    letters.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    Ok(letters)
}

fn strictness_letter(letter: &TaskMail) -> bool {
    letter
        .notice
        .as_ref()
        .is_some_and(|notice| notice.event == TaskNoticeEvent::StrictnessChanged)
}

/// The letters reported by an unread wait since the first letter arrived. Task-result escalation
/// counts only notices to the person. The idle wait also counts notices sent as role mail.
pub(crate) fn told_letters(
    store: &Store,
    role: &str,
    since: i64,
    include_role_mail: bool,
) -> Result<BTreeSet<String>, StoreError> {
    let mut told = BTreeSet::new();
    for (terminal, generation, _) in store.generations_after(role, since)? {
        if let Some(state) = store.claude_generation(&terminal, generation)? {
            told.extend(state.turn.told_letters);
            if include_role_mail {
                told.extend(state.turn.told_roles.into_keys());
            }
        }
    }
    Ok(told)
}

/// An idle agent whose mail has no wake, or a launch whose mail has yet to be taken.
fn unread(
    store: &Store,
    tab: &Tab,
    adapter: Option<&Generation>,
) -> Result<Option<Reading>, StoreError> {
    let idle = tab.asked.unwoken.filter(|idle| {
        tab.state == State::Running
            && parse_limit_timestamp(&tab.binding.state_since) == Some(*idle)
    });
    if !matches!(tab.state, State::Starting | State::Running) || (idle.is_none() && !tab.prompted) {
        return Ok(None);
    }
    // Told already, also before a restart: it is the same wait still.
    let stored;
    let adapter = if let Some(adapter) = adapter {
        Some(adapter)
    } else {
        stored = store.claude_generation(tab.id, tab.generation)?;
        stored.as_ref()
    };
    if idle.is_none() && adapter.is_none_or(|state| state.launch_mail.is_empty()) {
        return Ok(None);
    }
    let queued = unread_letters(store, &tab.binding.role_id)?;
    let Some(letter) = queued.first() else {
        return Ok(None);
    };
    let carried_mail = adapter.is_some_and(|state| carries_mail(state, &queued));
    if idle.is_none() && !carried_mail {
        return Ok(None);
    }
    let told = adapter
        .and_then(|state| state.turn.told_unread.as_ref())
        .filter(|told| told.letter == letter.id);
    let (generation, since) = told.map_or_else(
        || {
            let sent = parse_limit_timestamp(&letter.sent_at).unwrap_or_default();
            let since = if carried_mail {
                sent
            } else {
                idle.map_or(sent, |idle| idle.max(sent))
            };
            (tab.generation, since)
        },
        |told| (told.generation, told.since),
    );
    Ok(Some(Reading {
        wait: Waits {
            id: format!("unread:{generation}:{since}"),
            reason: WaitReason::Unread,
            since: timestamp(since),
            obstacle: None,
            paid_elsewhere: tab.asked.letters_kept.clone(),
            by_room: false,
        },
        queued,
        immediate_undated_notice: None,
    }))
}

pub(crate) fn carries_mail(adapter: &Generation, queued: &[TaskMail]) -> bool {
    queued
        .iter()
        .any(|letter| adapter.launch_mail.binary_search(&letter.id).is_ok())
}

/// A role ADE brought back by itself that should have gone on and stands (recovery.md, going on
/// with the work).
fn resumed_idle(store: &Store, tab: &Tab) -> Result<Option<Waits>, StoreError> {
    if tab.binding.session_mode != AdapterSessionMode::Resume {
        return Ok(None);
    }
    let Some((at, reason)) = store.continuation(&tab.binding.role_id, tab.generation)? else {
        return Ok(None);
    };
    let began = store
        .claude_generation(tab.id, tab.generation)?
        .is_none_or(|state| state.began_turn());
    Ok(stands_resumed(tab, (at, &reason), began))
}

/// `began` says that the client reported a message or a turn of this generation.
fn stands_resumed(tab: &Tab, (at, reason): (i64, &str), began: bool) -> Option<Waits> {
    let binding = tab.binding;
    if began
        || tab.state != State::Running
        || tab.asked.addressed
        || !super::continuation::leaves_standing(reason)
        || !matches!(
            binding.state,
            AdapterState::Starting
                | AdapterState::Unknown
                | AdapterState::WaitingInput
                | AdapterState::Running
        )
    {
        return None;
    }
    // Claude Code is shown as running from a start with a message, before any turn. The others
    // change their state only with a turn, and Antigravity CLI reports nothing else of one.
    let moved = binding.client != AccountClient::ClaudeCode
        && (binding.state == AdapterState::Running
            || parse_limit_timestamp(&binding.state_since).is_some_and(|since| since > at));
    (!moved).then(|| Waits {
        id: format!("resumed_idle:{}", tab.generation),
        reason: WaitReason::ResumedIdle,
        since: timestamp(at),
        obstacle: None,
        paid_elsewhere: None,
        by_room: false,
    })
}

impl Asked {
    pub fn reason(&self) -> WaitReason {
        if self.question {
            WaitReason::Question
        } else {
            WaitReason::Permission
        }
    }
}

/// The id of a wait for a request that has an id in its client.
pub(crate) fn request_id(generation: u64, request: &str) -> String {
    format!("permission:{generation}:{request}")
}

/// The id a notice and its row share for one request.
pub(crate) fn permission_id(generation: u64, asked: &Asked, since: i64) -> String {
    match &asked.request {
        Some(request) => request_id(generation, request),
        None => format!("permission:{generation}:{since}"),
    }
}

pub(crate) fn limit_reset_id(generation: u64, since: i64) -> String {
    format!("limit_reset:{generation}:{since}")
}

pub(crate) const UNDATED_LIMIT_WAIT: &str = "limit_undated:";

/// Until when a dialogue at its limit goes on by adehq's line, where the person allowed that.
fn line_bound(tab: &Tab) -> Option<i64> {
    if !tab.binding.notes.contains(&AdapterNote::ManagedDialogue) {
        return None;
    }
    match tab.asked.reset {
        Some(reset) => (!reset.stands).then(|| reset.at.saturating_add(DECIDE_BOUND)),
        None => parse_limit_timestamp(&tab.binding.state_since)
            .map(|since| since.saturating_add(FIRST_READING_BOUND)),
    }
}

fn rule(tab: &Tab, moves: &Moves, now: i64) -> Option<Waits> {
    let binding = tab.binding;
    let since = parse_limit_timestamp(&binding.state_since).unwrap_or(now);
    let wait = |reason, name: &str| Waits {
        id: format!("{name}:{}:{since}", tab.generation),
        reason,
        since: timestamp(since),
        obstacle: None,
        paid_elsewhere: None,
        by_room: false,
    };
    let runs = tab.state == State::Running;
    let pending = binding.session.verification == AdapterVerification::Pending;
    match binding.state {
        // Before the binding Codex can only ask about ADE's hooks.
        AdapterState::WaitingApproval
            if runs && pending && binding.client == AccountClient::Codex =>
        {
            return Some(wait(WaitReason::HooksQuestion, "hooks_question"));
        }
        AdapterState::WaitingApproval if runs => {
            let since = tab
                .asked
                .again_at
                .map_or(since, |asked_at| asked_at.max(since));
            return Some(Waits {
                id: permission_id(tab.generation, &tab.asked, since),
                reason: tab.asked.reason(),
                since: timestamp(since),
                obstacle: None,
                paid_elsewhere: None,
                by_room: false,
            });
        }
        AdapterState::Starting | AdapterState::Unknown
            if runs
                && pending
                && (reports_at_start(binding) && now.saturating_sub(since) >= START_BOUND
                    || silent_start(tab)) =>
        {
            return Some(wait(WaitReason::StartUnconfirmed, "start_unconfirmed"));
        }
        _ => {}
    }
    if moves.running {
        return None;
    }
    let limited = runs && binding.state == AdapterState::AtLimit;
    let reset = tab.asked.reset.filter(|_| limited);
    if reset.is_some_and(|reset| reset.stands && !reset.written) {
        return Some(Waits {
            id: limit_reset_id(tab.asked.limit_of.unwrap_or(tab.generation), since),
            reason: WaitReason::LimitReset,
            since: timestamp(since),
            obstacle: tab.asked.obstacle,
            paid_elsewhere: tab.asked.paid_elsewhere.clone(),
            by_room: tab.asked.by_room,
        });
    }
    if let Some((id, at)) = &moves.blocked {
        return Some(Waits {
            id: id.clone(),
            reason: WaitReason::MoveBlocked,
            since: at.clone(),
            obstacle: None,
            paid_elsewhere: None,
            by_room: false,
        });
    }
    let own_move = if moves.automatic { OWN_MOVE_BOUND } else { 0 };
    let begins = stands_since(binding, since, now)
        .filter(|_| limited)?
        .saturating_add(own_move);
    let over = reset.is_some_and(|reset| {
        reset.stands || begins >= reset.at && now < reset.at.saturating_add(DECIDE_BOUND)
    });
    (now >= begins && !over).then(|| wait(WaitReason::Limit, "limit"))
}

fn silent_start(tab: &Tab) -> bool {
    tab.prompted
        && tab.binding.client == AccountClient::Codex
        && tab
            .asked
            .silent
            .is_some_and(|for_ms| for_ms >= SILENT_START_BOUND)
}

/// Only these clients report before the first message, so only their silence says something. A
/// tab whose hooks are known to be off says so itself.
fn reports_at_start(binding: &AdapterBinding) -> bool {
    matches!(
        binding.client,
        AccountClient::ClaudeCode | AccountClient::QwenCode
    ) && !binding.notes.iter().any(|note| {
        matches!(
            note,
            AdapterNote::HooksDisabled | AdapterNote::UnsupportedVersion
        )
    })
}

/// Since when a limit will not pass without the person; `None` while the client may go on by
/// itself, as Claude Code does in a terminal until it is idle or lets its own reset go by. In the
/// managed dialogue it runs with `--print`, which has no such waiting.
fn stands_since(binding: &AdapterBinding, since: i64, now: i64) -> Option<i64> {
    if binding.client != AccountClient::ClaudeCode
        || binding.notes.contains(&AdapterNote::ManagedDialogue)
    {
        return Some(since);
    }
    let idle = binding
        .idle_confirmed_at
        .as_deref()
        .and_then(parse_limit_timestamp);
    let let_go = || {
        let reset = binding.limit.as_ref()?.resets_at.as_deref()?;
        let at = parse_limit_timestamp(reset)?.saturating_add(RESUME_BOUND);
        (at <= now).then_some(at)
    };
    idle.or_else(let_go).map(|at| at.max(since))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::agents::{
        AdapterLimit, AdapterLimitKind, AdapterLimitSource, AdapterSession, AdapterSessionMode,
    };
    use AccountClient::{Antigravity, ClaudeCode, Codex, OpenCode2, QwenCode};
    use AdapterState::{AtLimit, Ended, Running, Starting, Unknown, WaitingApproval, WaitingInput};
    use AdapterVerification::{Pending, Unverified, Verified};

    const AT: i64 = 1_797_000_000_000;
    const CLIENTS: [AccountClient; 5] = [ClaudeCode, Codex, QwenCode, Antigravity, OpenCode2];

    fn binding(
        client: AccountClient,
        state: AdapterState,
        verification: AdapterVerification,
    ) -> AdapterBinding {
        AdapterBinding {
            role_id: "role".into(),
            client,
            session_mode: AdapterSessionMode::New,
            model: None,
            effort: None,
            session: AdapterSession {
                client,
                id: None,
                bound_by: None,
                verification,
                resumable: false,
                bound_at: None,
            },
            state,
            state_since: timestamp(AT),
            idle_confirmed_at: None,
            limit: None,
            last_error: None,
            usage: None,
            notes: vec![],
            gate_stop: None,
            profile: None,
        }
    }

    fn tab(binding: &AdapterBinding) -> Tab<'_> {
        Tab {
            id: "tab",
            project: Some("project"),
            state: State::Running,
            generation: 3,
            binding,
            prompted: false,
            asked: Asked::default(),
        }
    }

    /// The reason `after` milliseconds from the state's start.
    fn reason(binding: &AdapterBinding, moves: &Moves, after: i64) -> Option<WaitReason> {
        rule(&tab(binding), moves, AT + after).map(|wait| wait.reason)
    }

    #[test]
    fn each_client_waits_by_one_table() {
        let hour = 3_600_000;
        for client in CLIENTS {
            let starts = matches!(client, ClaudeCode | QwenCode);
            let codex = client == Codex;
            // Claude Code may go on by itself.
            let limit = (client != ClaudeCode).then_some(WaitReason::Limit);
            for (state, verification, after, expected) in [
                (WaitingApproval, Verified, 0, Some(WaitReason::Permission)),
                (
                    WaitingApproval,
                    Pending,
                    0,
                    Some(if codex {
                        WaitReason::HooksQuestion
                    } else {
                        WaitReason::Permission
                    }),
                ),
                (AtLimit, Verified, 0, limit),
                (AtLimit, Verified, hour, limit),
                (Starting, Pending, START_BOUND - 1, None),
                (
                    Starting,
                    Pending,
                    START_BOUND,
                    starts.then_some(WaitReason::StartUnconfirmed),
                ),
                (
                    Unknown,
                    Pending,
                    START_BOUND,
                    starts.then_some(WaitReason::StartUnconfirmed),
                ),
                // The report came, and the wait goes with it.
                (WaitingInput, Verified, START_BOUND, None),
                (Running, Verified, hour, None),
                // A finished turn is no wait, however long ago it was.
                (WaitingInput, Verified, hour, None),
                (Unknown, Unverified, hour, None),
                (Ended, Verified, hour, None),
            ] {
                assert_eq!(
                    reason(
                        &binding(client, state, verification),
                        &Moves::default(),
                        after
                    ),
                    expected,
                    "{client:?} {state:?} {verification:?} after {after} ms"
                );
            }
        }
    }

    #[test]
    fn a_codex_start_with_a_message_waits_once_its_screen_stands_still() {
        let start = |state, verification, prompted, silent| {
            let binding = binding(Codex, state, verification);
            let tab = Tab {
                prompted,
                asked: Asked {
                    silent,
                    ..Asked::default()
                },
                ..tab(&binding)
            };
            rule(&tab, &Moves::default(), AT + 3_600_000).map(|wait| wait.reason)
        };
        let waits = Some(WaitReason::StartUnconfirmed);
        let bound = Some(SILENT_START_BOUND);
        assert_eq!(start(Starting, Pending, true, bound), waits);
        assert_eq!(start(Unknown, Pending, true, bound), waits);
        // Its screen moved, so a turn may run that no hook reports.
        let moved = Some(SILENT_START_BOUND - 1);
        assert_eq!(start(Starting, Pending, true, moved), None);
        // A turn has ended.
        assert_eq!(start(Starting, Pending, true, None), None);
        // Nothing was asked of it, so it is right to be silent.
        assert_eq!(start(Unknown, Pending, false, bound), None);
        assert_eq!(start(WaitingInput, Verified, true, bound), None);
    }

    #[test]
    fn a_start_with_its_hooks_off_is_not_a_wait() {
        for note in [AdapterNote::HooksDisabled, AdapterNote::UnsupportedVersion] {
            let mut binding = binding(ClaudeCode, Starting, Pending);
            binding.notes.push(note);
            assert_eq!(reason(&binding, &Moves::default(), START_BOUND), None);
        }
    }

    #[test]
    fn a_claude_limit_waits_once_claude_will_not_go_on() {
        let mut idle = binding(ClaudeCode, AtLimit, Verified);
        idle.idle_confirmed_at = Some(timestamp(AT + 5_000));
        assert_eq!(
            reason(&idle, &Moves::default(), 5_000),
            Some(WaitReason::Limit)
        );
        let mut reset = binding(ClaudeCode, AtLimit, Verified);
        reset.limit = Some(AdapterLimit {
            kind: AdapterLimitKind::UsageLimit,
            resets_at: Some(timestamp(AT + 10_000)),
            source: AdapterLimitSource::Forwarder,
        });
        let passed = 10_000 + RESUME_BOUND;
        assert_eq!(reason(&reset, &Moves::default(), passed - 1), None);
        assert_eq!(
            reason(&reset, &Moves::default(), passed),
            Some(WaitReason::Limit)
        );
    }

    #[test]
    fn a_claude_limit_in_the_dialogue_waits_at_once_and_after_ades_own_move() {
        let terminal = binding(ClaudeCode, AtLimit, Verified);
        let mut dialogue = terminal.clone();
        dialogue.notes.push(AdapterNote::ManagedDialogue);
        let none = Moves::default();
        assert_eq!(reason(&terminal, &none, 0), None);
        assert_eq!(reason(&dialogue, &none, 0), Some(WaitReason::Limit));

        let automatic = Moves {
            automatic: true,
            ..Moves::default()
        };
        assert_eq!(reason(&dialogue, &automatic, OWN_MOVE_BOUND - 1), None);
        assert_eq!(
            reason(&dialogue, &automatic, OWN_MOVE_BOUND),
            Some(WaitReason::Limit)
        );
        let moving = Moves {
            running: true,
            ..Moves::default()
        };
        assert_eq!(reason(&dialogue, &moving, OWN_MOVE_BOUND), None);
        // The wait that a move interrupted keeps its id, so it is told once.
        let id = |after| rule(&tab(&dialogue), &none, AT + after).unwrap().id;
        assert_eq!(id(0), id(OWN_MOVE_BOUND));

        dialogue.state = Running;
        assert_eq!(reason(&dialogue, &none, 0), None);
    }

    #[test]
    fn a_limit_waits_after_the_move_ade_makes_itself() {
        let codex = binding(Codex, AtLimit, Verified);
        let automatic = Moves {
            automatic: true,
            ..Moves::default()
        };
        assert_eq!(reason(&codex, &automatic, OWN_MOVE_BOUND - 1), None);
        assert_eq!(
            reason(&codex, &automatic, OWN_MOVE_BOUND),
            Some(WaitReason::Limit)
        );
        let moving = Moves {
            running: true,
            blocked: Some(("block".into(), timestamp(AT))),
            automatic: true,
        };
        assert_eq!(reason(&codex, &moving, OWN_MOVE_BOUND), None);
    }

    #[test]
    fn a_reset_takes_the_place_of_the_limit_until_the_person_writes() {
        let codex = binding(Codex, AtLimit, Verified);
        let at = |stands, written, after: i64| {
            let reset = Some(Reset {
                at: AT + 100_000,
                stands,
                written,
            });
            let tab = Tab {
                asked: Asked {
                    reset,
                    ..Asked::default()
                },
                ..tab(&codex)
            };
            rule(&tab, &Moves::default(), AT + after)
        };
        let limit = |after| at(false, false, after).map(|wait| wait.reason);
        // A limit that waited already goes on waiting while the core looks.
        assert_eq!(limit(50_000), Some(WaitReason::Limit));
        assert_eq!(limit(100_001), Some(WaitReason::Limit));
        let wait = at(true, false, 160_000).unwrap();
        assert_eq!(wait.reason, WaitReason::LimitReset);
        assert_eq!(wait.id, limit_reset_id(3, AT));
        assert_eq!(wait.since, timestamp(AT));
        assert_eq!(at(true, false, 900_000).unwrap(), wait);
        assert_eq!(at(true, true, 160_000), None);
    }

    #[test]
    fn no_limit_begins_to_wait_between_a_reset_and_the_decision() {
        let mut claude = binding(ClaudeCode, AtLimit, Verified);
        claude.limit = Some(AdapterLimit {
            kind: AdapterLimitKind::UsageLimit,
            resets_at: Some(timestamp(AT + 10_000)),
            source: AdapterLimitSource::Forwarder,
        });
        let reason = |after| {
            let reset = Some(Reset {
                at: AT + 10_000,
                stands: false,
                written: false,
            });
            let tab = Tab {
                asked: Asked {
                    reset,
                    ..Asked::default()
                },
                ..tab(&claude)
            };
            rule(&tab, &Moves::default(), AT + after).map(|wait| wait.reason)
        };
        assert_eq!(reason(10_000 + RESUME_BOUND), None);
        assert_eq!(reason(10_000 + DECIDE_BOUND - 1), None);
        // The core could not decide, so the limit is what the person is told.
        assert_eq!(reason(10_000 + DECIDE_BOUND), Some(WaitReason::Limit));
    }

    #[test]
    fn only_a_dialogue_waits_for_adehqs_line() {
        let mut dialogue = binding(ClaudeCode, AtLimit, Verified);
        assert_eq!(line_bound(&tab(&dialogue)), None);
        dialogue.notes.push(AdapterNote::ManagedDialogue);
        let bound = |reset| {
            line_bound(&Tab {
                asked: Asked {
                    reset,
                    ..Asked::default()
                },
                ..tab(&dialogue)
            })
        };
        assert_eq!(bound(None), Some(AT + FIRST_READING_BOUND));
        let reset = Reset {
            at: AT + 100_000,
            stands: false,
            written: false,
        };
        assert_eq!(bound(Some(reset)), Some(AT + 100_000 + DECIDE_BOUND));
        let stands = Reset {
            stands: true,
            ..reset
        };
        assert_eq!(bound(Some(stands)), None);
    }

    #[test]
    fn a_refused_move_stands_for_its_limit_and_yields_to_a_request() {
        let moves = Moves {
            blocked: Some(("block".into(), timestamp(AT + 7))),
            ..Moves::default()
        };
        let limited = binding(Codex, AtLimit, Verified);
        let wait = rule(&tab(&limited), &moves, AT + 10).unwrap();
        assert_eq!(wait.reason, WaitReason::MoveBlocked);
        assert_eq!((wait.id, wait.since), ("block".into(), timestamp(AT + 7)));
        let asks = binding(Codex, WaitingApproval, Verified);
        assert_eq!(reason(&asks, &moves, 10), Some(WaitReason::Permission));
        assert_eq!(
            reason(&binding(Codex, Running, Verified), &moves, 10),
            Some(WaitReason::MoveBlocked)
        );
    }

    #[test]
    fn a_tab_that_does_not_run_asks_nothing() {
        for state in [State::Starting, State::Exited, State::Lost, State::Closed] {
            for shown in [WaitingApproval, AtLimit, Starting] {
                let binding = binding(QwenCode, shown, Pending);
                let stopped = Tab {
                    state,
                    ..tab(&binding)
                };
                assert_eq!(
                    rule(&stopped, &Moves::default(), AT + 3_600_000),
                    None,
                    "{state:?} {shown:?}"
                );
            }
        }
    }

    #[test]
    fn the_id_stays_for_one_wait_and_changes_with_the_next() {
        let binding = binding(ClaudeCode, WaitingApproval, Verified);
        let id = |asked: Asked, now: i64| {
            rule(
                &Tab {
                    asked,
                    ..tab(&binding)
                },
                &Moves::default(),
                now,
            )
            .unwrap()
            .id
        };
        let first = id(Asked::default(), AT);
        assert_eq!(id(Asked::default(), AT + 60_000), first);
        // After a denial the state stays, and only the next request says that it is another.
        let again = Asked {
            again_at: Some(AT + 9_000),
            ..Asked::default()
        };
        assert_ne!(id(again, AT + 9_000), first);
        let request = |name: &str| Asked {
            request: Some(name.into()),
            ..Asked::default()
        };
        assert_ne!(id(request("one"), AT), id(request("two"), AT));
        let question = Tab {
            asked: Asked {
                question: true,
                ..request("one")
            },
            ..tab(&binding)
        };
        let wait = rule(&question, &Moves::default(), AT).unwrap();
        assert_eq!(wait.reason, WaitReason::Question);
        assert_eq!(wait.id, id(request("one"), AT));
        assert_eq!(id(request("one"), AT), id(request("one"), AT + 500));
    }

    #[test]
    fn a_resumed_role_waits_only_while_it_stands() {
        let stands = |binding: &AdapterBinding, reason: &str, began: bool| {
            stands_resumed(&tab(binding), (AT + 1000, reason), began).map(|wait| wait.reason)
        };
        let waits = Some(WaitReason::ResumedIdle);
        for client in CLIENTS {
            let mut idle = binding(client, WaitingInput, Verified);
            for (reason, expected) in [
                ("unconfirmed", waits),
                ("already_sent", waits),
                ("no_transport", waits),
                ("unconfirmed_turn", waits),
                ("not_ready", waits),
                ("policy", waits),
                ("account", waits),
                // It goes on, had nothing open, or somebody else has it.
                ("sent", None),
                ("delivered", None),
                ("nothing_open", None),
                ("person_wrote", None),
                ("working", None),
                ("waiting", None),
                ("duty", None),
                ("handover", None),
            ] {
                assert_eq!(
                    stands(&idle, reason, false),
                    expected,
                    "{client:?} {reason}"
                );
            }
            assert_eq!(stands(&idle, "unconfirmed", true), None, "{client:?}");
            let mut addressed = tab(&idle);
            addressed.asked.addressed = true;
            assert!(stands_resumed(&addressed, (AT, "unconfirmed"), false).is_none());
            let mut closed = tab(&idle);
            closed.state = State::Exited;
            assert!(stands_resumed(&closed, (AT, "unconfirmed"), false).is_none());
            for state in [WaitingApproval, AtLimit, Ended] {
                let other = binding(client, state, Verified);
                assert_eq!(stands(&other, "unconfirmed", false), None, "{client:?}");
            }
            // A client that reports no turn shows one by a later state, or by running. Claude
            // Code is shown as running from its start with a message.
            let running = binding(client, Running, Verified);
            let claude = client == ClaudeCode;
            assert_eq!(
                stands(&running, "unconfirmed", false),
                claude.then_some(WaitReason::ResumedIdle),
                "{client:?}"
            );
            idle.state_since = timestamp(AT + 2000);
            assert_eq!(
                stands(&idle, "no_transport", false),
                claude.then_some(WaitReason::ResumedIdle),
                "{client:?}"
            );
        }
        // One wait per generation: its id does not move with the state.
        let idle = binding(ClaudeCode, WaitingInput, Verified);
        let wait = stands_resumed(&tab(&idle), (AT, "unconfirmed"), false).unwrap();
        assert_eq!(wait.id, "resumed_idle:3");
        assert_eq!(wait.since, timestamp(AT));
    }
}
