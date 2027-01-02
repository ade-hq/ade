//! Durable Claude Code session state and transcript cursors in the S2 store.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use rusqlite::{Connection, OptionalExtension, params};

use super::{
    EndReason, GenerationRecord, Millis, SessionEndProof, Store, StoreError, TerminalRecord,
    entities::{from_json, from_text, read_many, sqlite_integer, unsigned},
    spending::{self, Line, ResponseCharge, reader::PaidReader},
};
use crate::{
    agents::{opencode::choice::Model, overload::Overload, standing, turn_end::ToldUnread},
    claude::{
        CarriedLimit, Confirmation, Generation, LaunchPlan, ProfileDirectory, ProfileScope,
        Transcript, UsageRecord, compaction,
    },
    pick::{Allowed, CAPACITY_BLOCK_MS, CapacityBlock},
    supervisor::{now, settings::DocumentLanguage},
    wire::{
        accounts::{AccountBinding, MoveOutcome, MoveState, MoveTrigger},
        agents::{
            AccountClient, AdapterNote, AdapterSession, AdapterSessionMode, AdapterState,
            AdapterVerification,
        },
        control::CompactionReread,
        terminals::{DocumentLanguageDelivery, Shell, State, Survivors},
    },
};

/// Backstop for how long a cursor that moved without a counted record may stay
/// unsaved when no tick saves it sooner.
const CURSOR_FLUSH: Duration = Duration::from_secs(30);

/// What a read of a generation's transcripts found.
#[derive(Clone, Copy, Debug, Default)]
struct Drained {
    unreadable: bool,
    waiting_for_paid_file: bool,
    /// Compactions of the verified session (control.md 7.4).
    compactions: u32,
}

#[derive(Clone, Copy)]
enum UsageRead {
    Poll,
    Flush,
    Exited(Millis),
}

impl UsageRead {
    fn flush(self) -> bool {
        !matches!(self, Self::Poll)
    }

    fn exit_time(self) -> Option<Millis> {
        match self {
            Self::Exited(at) => Some(at),
            Self::Poll | Self::Flush => None,
        }
    }
}

impl From<bool> for UsageRead {
    fn from(drain: bool) -> Self {
        if drain { Self::Flush } else { Self::Poll }
    }
}

/// Terminal, generation and transcript path of one cursor row.
pub(super) type CursorKey = (String, u64, String);

/// The saved session a program was started on. A role's row keeps no arguments, so its tab names
/// none here.
pub(crate) fn saved_session(shell: &Shell) -> Option<(AccountClient, &str)> {
    let client = AccountClient::from_program(Path::new(&shell.program))?;
    let option = if client == AccountClient::Codex {
        "resume"
    } else {
        "--resume"
    };
    let at = shell.args.iter().position(|arg| arg == option)?;
    Some((client, shell.args.get(at + 1)?))
}

#[derive(Debug)]
pub struct PreparedLaunch {
    terminal: String,
    state: Generation,
    recorded: serde_json::Value,
    boundaries: Vec<(PathBuf, u64)>,
}

#[derive(serde::Deserialize)]
pub(crate) struct DocumentLanguageAtLaunch {
    pub(crate) delivery: DocumentLanguageDelivery,
    pub(crate) snapshot: Option<DocumentLanguage>,
}

pub(crate) struct SessionLease {
    pub(crate) role: String,
    pub(crate) terminal: String,
    pub(crate) generation: u64,
    pub(crate) active: bool,
}

impl PreparedLaunch {
    pub(crate) fn carried_limit(&self) -> Option<&CarriedLimit> {
        self.state.carried_limit.as_ref()
    }

    pub(crate) fn session(&self) -> Option<&str> {
        self.state.binding.session.id.as_deref()
    }

    /// Adds a note found after the launch was prepared and before it is written.
    pub(crate) fn add_note(&mut self, note: AdapterNote) -> Result<(), StoreError> {
        self.state.binding.notes.push(note);
        self.recorded["adapter"] = serde_json::to_value(&self.state)?;
        Ok(())
    }

    pub(super) fn write(&self, connection: &Connection) -> Result<(), StoreError> {
        let n = sqlite_integer(self.state.generation)?;
        let updated = connection.execute(
            "UPDATE generations SET launch = ?3 WHERE terminal_id = ?1 AND n = ?2",
            params![self.terminal, n, self.recorded.to_string()],
        )?;
        if updated != 1 {
            return Err(StoreError::InvalidData(
                "Claude generation has not been admitted",
            ));
        }
        for (path, length) in &self.boundaries {
            add_cursor(
                connection,
                &self.terminal,
                self.state.generation,
                path,
                *length,
            )?;
        }
        if let Some((role, _)) = role_values(connection, &self.terminal, &self.state)? {
            role.write(connection)?;
        }
        Ok(())
    }
}

impl Store {
    pub(crate) fn generation_sandbox(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<crate::wire::agents::SandboxMode, StoreError> {
        let value = self.connection.query_row(
            "SELECT json_extract(launch, '$.sandbox') FROM generations WHERE terminal_id = ?1 AND n = ?2",
            params![terminal, sqlite_integer(generation)?],
            |row| row.get::<_, Option<String>>(0),
        ).optional()?.flatten();
        Ok(value
            .as_deref()
            .map(|mode| serde_json::from_value(serde_json::Value::from(mode)))
            .transpose()?
            .unwrap_or_default())
    }

    /// The client that a person chose for the role of this tab. Its newest launch keeps it, and the
    /// next one takes it over. A generation that a hand-over never got to run has no launch.
    pub(crate) fn chosen_client(
        &self,
        terminal: &str,
    ) -> Result<Option<AccountClient>, StoreError> {
        let client = self
            .connection
            .query_row(
                "SELECT json_extract(launch, '$.chosen_client') FROM generations
                 WHERE terminal_id = ?1 AND launch IS NOT NULL ORDER BY n DESC LIMIT 1",
                [terminal],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten();
        Ok(client
            .map(|client| serde_json::from_value(serde_json::Value::from(client)))
            .transpose()?)
    }

    /// What a person started past the owner's rules for the role of this tab, as its newest launch
    /// keeps it. The outer `None`: a build without that rule wrote the launch.
    pub(crate) fn allowed(&self, terminal: &str) -> Result<Option<Option<Allowed>>, StoreError> {
        let launch = self
            .connection
            .query_row(
                "SELECT json_type(launch, '$.allowed'), json_extract(launch, '$.allowed')
                 FROM generations
                 WHERE terminal_id = ?1 AND launch IS NOT NULL ORDER BY n DESC LIMIT 1",
                [terminal],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                    ))
                },
            )
            .optional()?;
        match launch {
            None => Ok(Some(None)),
            Some((None, _)) => Ok(None),
            Some((Some(_), allowed)) => Ok(Some(
                allowed
                    .map(|allowed| serde_json::from_str(&allowed))
                    .transpose()?,
            )),
        }
    }

    pub(crate) fn set_profile_paths(&mut self, paths: std::sync::Arc<dyn ade_platform::Paths>) {
        self.profile_paths = Some(paths);
    }

    pub fn claude_generation(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<Option<Generation>, StoreError> {
        let data = self.connection.query_row(
            "SELECT json_extract(launch, '$.adapter'), json_extract(launch, '$.account_id'), started_at
             FROM generations WHERE terminal_id = ?1 AND n = ?2",
            params![terminal, sqlite_integer(generation)?],
            |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, Option<String>>(1)?, row.get(2)?)),
        ).optional()?;
        let Some((Some(text), account, started_at)) = data else {
            return Ok(None);
        };
        let mut state: Generation = serde_json::from_str(&text)?;
        state.profile =
            self.generation_profile(state.binding.client, account.as_deref(), started_at)?;
        Ok(Some(state))
    }

    pub(crate) fn document_language_at_launch(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<Option<DocumentLanguageAtLaunch>, StoreError> {
        let value: Option<String> = self
            .connection
            .query_row(
                "SELECT json_extract(launch, '$.document_language')
             FROM generations WHERE terminal_id = ?1 AND n = ?2",
                params![terminal, sqlite_integer(generation)?],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        value
            .map(|value| serde_json::from_str(&value))
            .transpose()
            .map_err(StoreError::from)
    }

    /// The model an OpenCode session last ran on, in whichever tab (adapters.md 6.8). A launch
    /// whose program never started ran on none.
    pub(crate) fn last_session_model(&self, session: &str) -> Result<Option<Model>, StoreError> {
        let model = self
            .connection
            .query_row(
                "SELECT json_extract(launch, '$.adapter.session_model') FROM generations
                 WHERE json_extract(launch, '$.client') = ?1 AND process IS NOT NULL
                   AND json_extract(launch, '$.adapter.binding.session.id') = ?2
                   AND json_extract(launch, '$.adapter.session_model') IS NOT NULL
                 ORDER BY started_at DESC, n DESC LIMIT 1",
                params![
                    super::entities::enum_text(AccountClient::OpenCode2)?,
                    session
                ],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        model
            .map(|model| serde_json::from_str(&model).map_err(StoreError::from))
            .transpose()
    }

    fn generation_profile(
        &self,
        client: AccountClient,
        account: Option<&str>,
        started_at: i64,
    ) -> Result<ProfileScope, StoreError> {
        let Some(paths) = &self.profile_paths else {
            return Ok(ProfileScope::Unscoped);
        };
        let Some(id) = account.filter(|id| !id.is_empty()) else {
            // A plain or sandbox generation has no account attribution.
            return Ok(ProfileScope::Unscoped);
        };
        if let Some(row) = self
            .account(id)?
            .filter(|row| !row.profile_retired && row.account.client == client)
            .filter(|row| row.created_at <= started_at)
        {
            return Ok(ProfileScope::Bound(
                paths.clone(),
                ProfileDirectory::registered(&row),
            ));
        }
        Ok(ProfileScope::Unavailable)
    }

    pub(crate) fn launch_profile(&self, plan: &LaunchPlan) -> Result<ProfileScope, StoreError> {
        self.generation_profile(
            plan.generation.binding.client,
            plan.recorded["account_id"].as_str(),
            now(),
        )
    }

    /// Attach a plan to an existing generation.
    pub fn put_claude_plan(&mut self, terminal: &str, plan: &LaunchPlan) -> Result<(), StoreError> {
        let launch = self.prepare_claude_launch(terminal, plan)?;
        self.apply(&[super::Change::PutClaudeLaunch(&launch)])
    }

    /// Adds a note found after the generation's launch was written.
    pub(crate) fn add_launch_note(
        &mut self,
        terminal: &str,
        generation: u64,
        note: AdapterNote,
    ) -> Result<(), StoreError> {
        let mut state =
            self.claude_generation(terminal, generation)?
                .ok_or(StoreError::InvalidData(
                    "Claude generation has not been admitted",
                ))?;
        state.binding.notes.push(note);
        self.save_claude(terminal, &state)
    }

    /// Drain the old reader and capture the boundary before reserving the new generation.
    pub(crate) fn prepare_claude_launch(
        &mut self,
        terminal: &str,
        plan: &LaunchPlan,
    ) -> Result<PreparedLaunch, StoreError> {
        let mut state = plan.generation.clone();
        state.profile = self.launch_profile(plan)?;
        state.profile.require_current()?;
        if state.previous.is_none() {
            state.previous = self
                .role_session(terminal)?
                .filter(|session| session.client == state.binding.client);
        }
        // OpenCode keeps its sessions in the account's database, so there is no file to read on from.
        let boundaries = if state.binding.session_mode == AdapterSessionMode::Resume
            && state.binding.client != AccountClient::OpenCode2
        {
            let id = state
                .binding
                .session
                .id
                .as_deref()
                .ok_or(StoreError::InvalidData("missing Claude resume id"))?;
            let transcript = Transcript::find_for(state.binding.client, &state.home, id)?
                .ok_or(StoreError::InvalidData("missing Claude resume transcript"))?;
            let mut paths = transcript.subagents(state.binding.client)?;
            paths.push(transcript);
            let mut previous = BTreeSet::new();
            for transcript in &paths {
                if let Some(generation) =
                    self.previous_claude_cursor(terminal, state.generation, &transcript.path)?
                {
                    previous.insert(generation);
                }
            }
            for generation in previous {
                let ended_at = self
                    .generation(terminal, generation)?
                    .and_then(|row| row.ended_at);
                self.retry_claude_usage(terminal, generation, ended_at)?;
            }
            paths
                .into_iter()
                .map(|transcript| {
                    let length = transcript.path.metadata()?.len();
                    Ok((transcript.path, length))
                })
                .collect::<Result<Vec<_>, StoreError>>()?
        } else {
            Vec::new()
        };
        state.profile.require_current()?;
        let account = plan.recorded["account_id"].as_str();
        state.carried_limit = self.limit_still_stood_at(terminal, &state, account)?;
        if let Some(limit) = state
            .carried_limit
            .as_mut()
            .filter(|limit| limit.resets_at.is_none())
            && state.generation > 1
            && self
                .recovery_mark(terminal, state.generation - 1)?
                .stop
                .as_deref()
                == Some("stopped")
        {
            // A person's Stop ends the old wait. If the same undated limit still holds when
            // they resume, its new waiting time belongs to this start.
            limit.generation = state.generation;
            limit.since = now();
            limit.by_person = true;
        }
        if state.unfinished_undated_carry().is_some()
            || matches!(
                state.binding.client,
                AccountClient::Codex | AccountClient::Antigravity
            )
        {
            // These clients first report their session when a turn starts.
            state.takes_up_limit(now());
        }
        state.turn.told_unread = self.unread_told_before(terminal, &state)?;
        let mut recorded = plan.recorded.clone();
        recorded["adapter"] = serde_json::to_value(&state)?;
        Ok(PreparedLaunch {
            terminal: terminal.into(),
            state,
            recorded,
            boundaries,
        })
    }

    /// What the person was told of an unread letter while this session stood in its last generation.
    fn unread_told_before(
        &self,
        terminal: &str,
        launch: &Generation,
    ) -> Result<Option<ToldUnread>, StoreError> {
        let binding = &launch.binding;
        if binding.session_mode != AdapterSessionMode::Resume || launch.generation < 2 {
            return Ok(None);
        }
        let past = self.claude_generation(terminal, launch.generation - 1)?;
        Ok(past
            .filter(|past| {
                past.binding.client == binding.client
                    && past.binding.session.id == binding.session.id
            })
            .and_then(|past| past.turn.told_unread))
    }

    /// The limit that the session of this launch stood at when it last worked, if nothing tells the
    /// agent to go on now. The resumed client says nothing of it (recovery.md, a role that stands at
    /// its limit).
    fn limit_still_stood_at(
        &self,
        terminal: &str,
        launch: &Generation,
        account: Option<&str>,
    ) -> Result<Option<CarriedLimit>, StoreError> {
        // A recovery has decided about its line, and the wait `resumed_idle` follows that.
        if launch.prompt_passed() || launch.continuation.is_some() {
            return Ok(None);
        }
        Ok(self
            .limit_left_by(terminal, launch, account)?
            .filter(|limit| !launch.released_undated_resume || limit.resets_at.is_some()))
    }

    /// The limit that the session of this launch stood at when it last worked, on this account.
    pub(crate) fn limit_left_by(
        &self,
        terminal: &str,
        launch: &Generation,
        account: Option<&str>,
    ) -> Result<Option<CarriedLimit>, StoreError> {
        if launch.binding.session_mode != AdapterSessionMode::Resume {
            return Ok(None);
        }
        self.limit_left_by_session(
            terminal,
            launch.generation,
            &launch.binding.session,
            account,
        )
    }

    pub(crate) fn limit_left_by_session(
        &self,
        terminal: &str,
        generation: u64,
        binding: &AdapterSession,
        account: Option<&str>,
    ) -> Result<Option<CarriedLimit>, StoreError> {
        Ok(self
            .limit_before_resume(terminal, generation, binding, account)?
            .0)
    }

    /// The hold that stands and whether a fresh room answer has ended an undated stop.
    pub(crate) fn limit_before_resume(
        &self,
        terminal: &str,
        generation: u64,
        binding: &AdapterSession,
        account: Option<&str>,
    ) -> Result<(Option<CarriedLimit>, bool), StoreError> {
        self.limit_of_session(terminal, generation, binding, account, true)
    }

    /// The same for the question before a person's press. A start that a person let go on answers
    /// for that start alone: until a turn of its session has ended well, the stop before it still
    /// stands, also while that turn runs.
    pub(crate) fn limit_before_press(
        &self,
        terminal: &str,
        generation: u64,
        binding: &AdapterSession,
        account: Option<&str>,
    ) -> Result<Option<CarriedLimit>, StoreError> {
        Ok(self
            .limit_of_session(terminal, generation, binding, account, false)?
            .0)
    }

    /// `released`: a start that let the letters go on ends the stop before it.
    fn limit_of_session(
        &self,
        terminal: &str,
        generation: u64,
        binding: &AdapterSession,
        account: Option<&str>,
        released: bool,
    ) -> Result<(Option<CarriedLimit>, bool), StoreError> {
        let record = account.map(|id| self.account(id)).transpose()?.flatten();
        let keeps_undated = record
            .as_ref()
            .is_none_or(super::AccountRecord::keeps_undated_limit);
        let reading = record.as_ref().and_then(|row| row.account.limits.as_ref());
        let evidence_at = match (account, reading) {
            (Some(id), Some(reading)) => self.limit_evidence_at(id, reading)?,
            _ => None,
        };
        let claude = binding.client == AccountClient::ClaudeCode;
        let read_reset = |since| {
            reading.and_then(|reading| {
                if claude {
                    standing::claude_read_reset(reading, since)
                } else {
                    standing::read_reset(reading, since)
                }
            })
        };
        let codex = binding.client == AccountClient::Codex;
        let still_waits = |limit: CarriedLimit| {
            if limit.resets_at.is_some() {
                return (Some(limit), false);
            }
            let room = keeps_undated
                && reading.is_some_and(|reading| {
                    crate::agents::standing::room_after_stop(reading, evidence_at, limit.since)
                });
            ((keeps_undated && !room).then_some(limit), room)
        };
        let mut by_person = false;
        let mut resets_at = None;
        for n in (1..generation).rev() {
            let (Some(row), Some(past)) = (
                self.generation(terminal, n)?,
                self.claude_generation(terminal, n)?,
            ) else {
                return Ok((None, false));
            };
            if past.binding.client != binding.client || past.binding.session.id != binding.id {
                return Ok((None, false));
            }
            // The same that keeps the recovery away (duty.rs, `classify`).
            let mark = self.recovery_mark(terminal, n)?;
            by_person |= mark.stop.is_some()
                || (row.end_reason == Some(EndReason::Closed)
                    && !past.stopped_by_plan()
                    && !self.ended_by_move(&row)?);
            let bound = self.claude_account(terminal, n)?;
            let same = bound.is_some_and(|bound| Some(bound.account_id.as_str()) == account);
            if !released && !same {
                // What the session did on another account says nothing of a stop on this one.
                continue;
            }
            let ended = if codex {
                crate::agents::codex_binding::own_turn_ended_at(&past)
            } else {
                past.turn.end.as_ref().map(|end| end.at)
            };
            if n + 1 == generation
                && same
                && row.ended_at.is_none()
                && past.binding.state == AdapterState::AtLimit
            {
                if let Some(carried) = past.carried() {
                    let mut limit = carried.clone();
                    limit.resets_at = limit.resets_at.or_else(|| read_reset(limit.since));
                    if claude && limit.resets_at.is_none() {
                        limit.resets_at = self.live_limit_reset(terminal, n, limit.since)?;
                    }
                    return Ok(still_waits(limit));
                }
                let Some(since) =
                    crate::wire::accounts::parse_limit_timestamp(&past.binding.state_since)
                else {
                    return Ok((None, false));
                };
                let mut resets_at = past.limit_reset(i64::MIN).or_else(|| {
                    read_reset(if claude {
                        since
                    } else {
                        ended.unwrap_or(since)
                    })
                });
                if claude && resets_at.is_none() {
                    resets_at = self.live_limit_reset(terminal, n, since)?;
                }
                return Ok(still_waits(CarriedLimit {
                    generation: n,
                    since,
                    resets_at,
                    by_person,
                }));
            }
            if same {
                if !released && let Some(left) = past.left_limit() {
                    let reset = match left.resets_at.or(mark.resets_at) {
                        None => self.reset_of_stop(terminal, &past, left.since)?,
                        reset => reset,
                    };
                    return Ok(still_waits(CarriedLimit {
                        generation: n,
                        since: left.since,
                        resets_at: reset.or_else(|| read_reset(left.since)),
                        by_person,
                    }));
                }
                if let Some(carried) = past.unfinished_undated_carry().filter(|carried| {
                    past.ended_in != Some(AdapterState::AtLimit)
                        || past.turn.end.as_ref().is_none_or(|end| {
                            end.at <= carried.since
                                || end.outcome != crate::agents::turn_end::TurnOutcome::Failed
                        })
                }) {
                    let mut carried = carried.clone();
                    carried.by_person |= by_person;
                    carried.resets_at = mark.resets_at.or_else(|| read_reset(carried.since));
                    return Ok(still_waits(carried));
                }
                if released
                    && past.released_undated_resume
                    && row.end_reason != Some(EndReason::SpawnFailed)
                    && past.ended_in != Some(AdapterState::AtLimit)
                {
                    return Ok((None, false));
                }
                resets_at = resets_at.or(mark.resets_at);
                if !released && past.ended_in != Some(AdapterState::AtLimit) {
                    if past.ended_well_at().is_some() {
                        return Ok((None, false));
                    }
                    continue;
                }
            }
            let own_stop = codex
                .then(|| crate::agents::codex_binding::own_limit_ended_at(&past))
                .flatten();
            // A generation without a turn or its own stop leaves the session where it stood.
            // Codex may show only the end in the rollout. Qwen Code and Antigravity report no start.
            if !past.began_turn() && ended.is_none() && own_stop.is_none() {
                continue;
            }
            if !same || past.ended_in != Some(AdapterState::AtLimit) {
                return Ok((None, false));
            }
            let since = ended.max(own_stop).or(row.ended_at);
            return Ok(since.map_or((None, false), |since| {
                let resets_at = resets_at.or_else(|| read_reset(since));
                still_waits(CarriedLimit {
                    generation: n,
                    since,
                    resets_at,
                    by_person,
                })
            }));
        }
        Ok((None, false))
    }

    /// The date seen during this stop survives the adapter clearing its live state at exit.
    pub(crate) fn limit_at_end(
        &self,
        terminal: &str,
        state: &Generation,
    ) -> Result<Option<Option<Millis>>, StoreError> {
        let held = super::recovery::held_limit(state);
        if held != Some(None)
            || state.binding.client != AccountClient::ClaudeCode
            || state.binding.state != AdapterState::AtLimit
        {
            return Ok(held);
        }
        let Some(since) = crate::wire::accounts::parse_limit_timestamp(&state.binding.state_since)
        else {
            return Ok(held);
        };
        Ok(Some(self.reset_of_stop(terminal, state, since)?))
    }

    /// The reset of a stop of Claude Code that named none itself.
    pub(super) fn reset_of_stop(
        &self,
        terminal: &str,
        state: &Generation,
        since: Millis,
    ) -> Result<Option<Millis>, StoreError> {
        if state.binding.client != AccountClient::ClaudeCode {
            return Ok(None);
        }
        let reading = self
            .claude_account(terminal, state.generation)?
            .map(|account| self.account(&account.account_id))
            .transpose()?
            .flatten()
            .and_then(|account| account.account.limits);
        let reset = reading
            .as_ref()
            .and_then(|reading| standing::claude_read_reset(reading, since));
        match reset {
            Some(reset) => Ok(Some(reset)),
            None => self.live_limit_reset(terminal, state.generation, since),
        }
    }

    /// Whether a move to another account ended this generation, on either side of it. A move ends
    /// them as `closed` too, and while it runs nothing else does so without a mark of its own. A
    /// relaunch on another account is recorded as a move with its operation, and it stays the order
    /// of whoever asked for it.
    fn ended_by_move(&self, ended: &GenerationRecord) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM account_moves
             WHERE terminal_id = ?1 AND generation <= ?2 AND created_at <= ?3
               AND (finished_at IS NULL OR finished_at >= ?3)
               AND NOT (trigger = 'relaunch' AND op_id IS NOT NULL))",
            params![ended.terminal_id, sqlite_integer(ended.n)?, ended.ended_at],
            |row| row.get(0),
        )?)
    }

    /// The conversation stayed with the source when a managed move's admitted pick
    /// failed its pre-spawn eligibility check. A failed spawn alone does not prove this.
    pub(crate) fn conversation_generation(
        &self,
        terminal: &str,
        attempted: u64,
        client: AccountClient,
        session: Option<&str>,
    ) -> Result<u64, StoreError> {
        let Some(session) = session.filter(|_| client == AccountClient::ClaudeCode) else {
            return Ok(attempted);
        };
        let Some(failed) = self.generation(terminal, attempted)? else {
            return Ok(attempted);
        };
        if failed.end_reason != Some(EndReason::SpawnFailed)
            || failed.ended_at.is_none()
            || failed.process.is_some()
            || failed.tree.is_some()
            || failed.survivors != Survivors::None
        {
            return Ok(attempted);
        }
        let Some(pick) = self.pick_decision_of(terminal, attempted)? else {
            return Ok(attempted);
        };
        let Some(moved) = self.account_move(&pick.op_id)? else {
            return Ok(attempted);
        };
        if moved.terminal_id != terminal
            || moved.op_id.is_some()
            || moved.trigger != MoveTrigger::Relaunch
            || moved.state != MoveState::Failed
            || moved.outcome != Some(MoveOutcome::OldLost)
            || moved.generation.checked_add(1) != Some(attempted)
            || moved.client != client
            || moved.vendor_session_id != session
            || moved.from_account_id == moved.to_account_id
            || !moved.failure.as_ref().is_some_and(|failure| {
                failure.code == "no_account"
                    && failure
                        .details
                        .get("reason")
                        .and_then(|reason| reason.as_str())
                        == Some(crate::pick::NO_ELIGIBLE_OPTION)
            })
            || !self
                .claude_account(terminal, attempted)?
                .is_some_and(|account| account.account_id == moved.to_account_id)
        {
            return Ok(attempted);
        }
        let source = moved.generation;
        let started = self.generation(terminal, source)?.is_some_and(|record| {
            record.process.is_some()
                && record.ended_at.is_some()
                && record.survivors == Survivors::None
        });
        let same_session = self
            .claude_generation(terminal, source)?
            .is_some_and(|adapter| {
                let binding = adapter.binding.session;
                binding.client == client
                    && binding.id.as_deref() == Some(session)
                    && binding.verification == AdapterVerification::Verified
            });
        if started
            && same_session
            && self
                .claude_account(terminal, source)?
                .is_some_and(|account| account.account_id == moved.from_account_id)
        {
            return Ok(source);
        }
        Ok(attempted)
    }

    pub(crate) fn claude_account(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<Option<AccountBinding>, StoreError> {
        let launch: Option<String> = self
            .connection
            .query_row(
                "SELECT launch FROM generations WHERE terminal_id = ?1 AND n = ?2
             AND json_type(launch, '$.account_id') = 'text'",
                params![terminal, sqlite_integer(generation)?],
                |row| row.get(0),
            )
            .optional()?;
        launch
            .map(|launch| serde_json::from_str(&launch).map_err(StoreError::from))
            .transpose()
    }

    /// Whether this terminal previously held the verified Claude session in this account's home.
    pub(crate) fn held_claude_session_before(
        &self,
        terminal: &str,
        generation: u64,
        account: &str,
        home: &Path,
        session: &str,
    ) -> Result<bool, StoreError> {
        let Some(home) = home.to_str() else {
            return Ok(false);
        };
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM generations WHERE terminal_id = ?1 AND n < ?2
                 AND json_extract(launch, '$.account_id') = ?3
                 AND json_extract(launch, '$.adapter.home') = ?4
                 AND json_extract(launch, '$.adapter.binding.session.id') = ?5
                 AND json_extract(launch, '$.adapter.binding.session.client') = 'claude_code'
                 AND json_extract(launch, '$.adapter.binding.session.verification') = 'verified')",
            params![
                terminal,
                sqlite_integer(generation)?,
                account,
                home,
                session
            ],
            |row| row.get(0),
        )?)
    }

    /// What each generation, running or ended, noted about a model without capacity in the last
    /// half hour. Another kind of account has limits of its own there, so it says nothing about
    /// a subscription (pick.md, "An overloaded model").
    pub(crate) fn overloaded_models(&self, at: Millis) -> Result<Vec<CapacityBlock>, StoreError> {
        read_many(
            &self.connection,
            "SELECT a.client, entry.value AS overload
             FROM generations g
             JOIN accounts a ON a.id = json_extract(g.launch, '$.account_id')
             JOIN json_each(g.launch, '$.adapter.overloads') entry
             WHERE a.kind = 'subscription' AND (g.ended_at IS NULL OR g.ended_at > ?2)
               AND json_extract(entry.value, '$.at') > ?2
               AND json_extract(entry.value, '$.at') <= ?1",
            [at, at.saturating_sub(CAPACITY_BLOCK_MS)],
            |row| {
                let Overload { model, effort, at } = from_json(row, "overload")?;
                Ok(CapacityBlock {
                    client: from_text(row, "client")?,
                    model,
                    effort,
                    at,
                })
            },
        )
    }

    /// The spawn expectation and any subsequently verified session belong to the generation until exit is proved.
    ///
    /// A session id is a lease of its own vendor only: Claude Code and Qwen Code each keep their
    /// own session files, so the same text held by the other client's generation is not a holder.
    pub(crate) fn claude_lease(
        &self,
        id: &str,
        role: &str,
        client: AccountClient,
    ) -> Result<Option<SessionLease>, StoreError> {
        self.claude_lease_after_end(id, role, client, None)
    }

    /// The Stop receipt is built before the transaction writes the proved end.
    pub(crate) fn claude_lease_after_end(
        &self,
        id: &str,
        role: &str,
        client: AccountClient,
        proved_end: Option<(&str, u64)>,
    ) -> Result<Option<SessionLease>, StoreError> {
        let (ended_terminal, ended_generation) = match proved_end {
            Some((terminal, generation)) => (Some(terminal), Some(sqlite_integer(generation)?)),
            None => (None, None),
        };
        let holder = self.connection.query_row(
            "SELECT t.role_id, t.id, g.n, g.ended_at IS NULL
             FROM generations g JOIN terminals t ON t.id = g.terminal_id
             WHERE json_extract(g.launch, '$.client') = ?3
               AND (g.ended_at IS NULL OR (g.survivors = 'possible'
                    AND (g.state != 'ended' OR g.session_end_proof IS NOT ?4)))
               AND (?5 IS NULL OR t.id != ?5 OR g.n != ?6)
               AND (json_extract(g.launch, '$.session_id') = ?1
                    OR EXISTS (SELECT 1 FROM json_each(g.launch, '$.adapter.leased_sessions') WHERE value = ?1))
             ORDER BY t.role_id = ?2, g.n LIMIT 1",
            params![
                id,
                role,
                super::entities::enum_text(client)?,
                serde_json::to_string(&SessionEndProof::for_client(client))?,
                ended_terminal,
                ended_generation,
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, i64>(2)?, row.get(3)?)),
        ).optional()?;
        holder
            .map(|(role, terminal, n, active)| {
                Ok(SessionLease {
                    role,
                    terminal,
                    generation: unsigned(n)?,
                    active,
                })
            })
            .transpose()
    }

    pub(crate) fn has_session_end_proof(
        &self,
        terminal: &str,
        generation: u64,
        client: AccountClient,
    ) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM generations
             WHERE terminal_id = ?1 AND n = ?2 AND state = 'ended' AND ended_at IS NOT NULL
               AND session_end_proof = ?3)",
            params![
                terminal,
                sqlite_integer(generation)?,
                serde_json::to_string(&SessionEndProof::for_client(client))?,
            ],
            |row| row.get(0),
        )?)
    }

    /// The plain terminal that was started on this saved session and may still run it, other than
    /// `own`. Its program is the client itself, so a tab whose program ended holds nothing. One that
    /// was lost with an earlier core holds the session until its processes are proved gone, or the
    /// person closes it.
    pub(crate) fn session_terminal(
        &self,
        client: AccountClient,
        id: &str,
        own: &str,
    ) -> Result<Option<TerminalRecord>, StoreError> {
        for row in self.terminals(None, false)? {
            if row.id == own || saved_session(&row.shell) != Some((client, id)) {
                continue;
            }
            let runs = match row.state {
                State::Starting | State::Running => true,
                State::Lost => self
                    .generation(&row.id, row.generation)?
                    .is_some_and(|generation| generation.survivors == Survivors::Possible),
                State::Exited | State::Closed => false,
            };
            if runs {
                return Ok(Some(row));
            }
        }
        Ok(None)
    }

    /// Adoption excludes role conversations for the lifetime of their stored records.
    pub(crate) fn role_session_ids(
        &self,
        client: AccountClient,
    ) -> Result<BTreeSet<String>, StoreError> {
        let mut query = self.connection.prepare(
            "WITH launches AS (
                 SELECT g.launch FROM generations g JOIN terminals t ON t.id = g.terminal_id
                 WHERE t.role_id IS NOT NULL AND json_extract(g.launch, '$.client') = ?1
             ), ids AS (
                 SELECT json_extract(launch, '$.session_id') AS id FROM launches
                 UNION ALL
                 SELECT json_extract(launch, '$.adapter.binding.session.id') FROM launches
                 UNION ALL
                 SELECT lease.value FROM launches, json_each(launch, '$.adapter.leased_sessions') lease
                 UNION ALL
                 SELECT json_extract(session, '$.id') FROM roles
                 WHERE json_extract(session, '$.client') = ?1
                 UNION ALL
                 SELECT json_extract(entry.value, '$.id') FROM roles, json_each(history) entry
                 WHERE json_extract(entry.value, '$.client') = ?1
             ) SELECT DISTINCT id FROM ids WHERE typeof(id) = 'text'",
        )?;
        Ok(query
            .query_map([super::entities::enum_text(client)?], |row| row.get(0))?
            .collect::<Result<_, _>>()?)
    }

    /// Persist the adapter state and the role row it drives. A state that is
    /// already stored writes nothing, and the role row is rewritten only when
    /// one of its own columns changes.
    pub(crate) fn save_claude(
        &mut self,
        terminal: &str,
        state: &Generation,
    ) -> Result<(), StoreError> {
        self.save_claude_with_cursors(terminal, state, false)
    }

    pub(crate) fn set_mail_resume_refusal(
        &self,
        terminal: &str,
        generation: u64,
        refusal: crate::wire::terminals::MailResumeRefusal,
    ) -> Result<(), StoreError> {
        self.connection.execute(
            "UPDATE generations SET launch = json_set(launch, '$.adapter.mail_resume_refusal', ?3)
             WHERE terminal_id = ?1 AND n = ?2 AND ended_at IS NOT NULL
               AND json_extract(launch, '$.adapter.mail_resume_refusal') IS NOT NULL",
            params![
                terminal,
                sqlite_integer(generation)?,
                super::entities::enum_text(refusal)?
            ],
        )?;
        Ok(())
    }

    /// Consume the failback of an ended generation without publishing the
    /// old adapter as the role's current state.
    pub(crate) fn consume_failback(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<bool, StoreError> {
        Ok(self.connection.execute(
            "UPDATE generations SET launch = json_remove(launch, '$.adapter.failback_plan')
             WHERE terminal_id = ?1 AND n = ?2
               AND json_type(launch, '$.adapter.failback_plan') = 'object'",
            params![terminal, sqlite_integer(generation)?],
        )? == 1)
    }

    /// Give a consumed failback back: the account could not take the session just then.
    pub(crate) fn restore_failback(
        &self,
        terminal: &str,
        generation: u64,
        plan: crate::store::account_plan::AccountPlanRevision,
    ) -> Result<(), StoreError> {
        self.connection.execute(
            "UPDATE generations SET launch = json_set(launch, '$.adapter.failback_plan', json(?3))
             WHERE terminal_id = ?1 AND n = ?2 AND json_type(launch, '$.adapter') = 'object'",
            params![
                terminal,
                sqlite_integer(generation)?,
                serde_json::to_string(&plan)?
            ],
        )?;
        Ok(())
    }

    /// The person's stop of an agent that ran, from before it ends: whoever gave out its work hears
    /// who did it, also when the core ends in between.
    pub(crate) fn mark_stopped_by_person(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<(), StoreError> {
        self.connection.execute(
            "UPDATE generations
             SET launch = json_set(launch, '$.adapter.stopped_by_person', json('true'))
             WHERE terminal_id = ?1 AND n = ?2 AND json_type(launch, '$.adapter') = 'object'",
            params![terminal, sqlite_integer(generation)?],
        )?;
        Ok(())
    }

    /// `save_claude`, and when `with_cursors` is set, in the same transaction
    /// the cursors of this generation that moved without a counted record.
    /// The observed length and the cursor that read up to it then become
    /// durable together, with no commit of their own.
    pub(crate) fn save_claude_with_cursors(
        &mut self,
        terminal: &str,
        state: &Generation,
        with_cursors: bool,
    ) -> Result<(), StoreError> {
        self.save_claude_state(terminal, state, with_cursors, None)
    }

    /// Commit the unread notice and the record that keeps it from being sent twice.
    pub(crate) fn save_claude_with_unread_notice(
        &mut self,
        terminal: &str,
        state: &Generation,
        notice: &super::tasks::PlainNotice,
    ) -> Result<(), StoreError> {
        self.save_claude_state(terminal, state, false, Some(notice))
    }

    fn save_claude_state(
        &mut self,
        terminal: &str,
        state: &Generation,
        with_cursors: bool,
        notice: Option<&super::tasks::PlainNotice>,
    ) -> Result<(), StoreError> {
        if with_cursors {
            state.profile.require_current()?;
        }
        let moved = if with_cursors {
            self.pending_for(terminal, state.generation)
        } else {
            Vec::new()
        };
        let write = AdapterWrite::read(&self.connection, terminal, state)?;
        if !write.changed() && moved.is_empty() && notice.is_none() {
            return Ok(());
        }
        let tx = self.connection.transaction()?;
        for (key, read) in &moved {
            store_cursor(&tx, key, *read)?;
        }
        write.write_to(&tx, terminal, state)?;
        if let Some(notice) = notice {
            super::tasks::put_plain_notice(&tx, notice)?;
        }
        if with_cursors {
            state.profile.require_current()?;
        }
        tx.commit()?;
        for (key, _) in moved {
            self.pending_cursors.remove(&key);
        }
        Ok(())
    }

    /// Cursors of one generation that moved without a counted record.
    fn pending_for(&self, terminal: &str, generation: u64) -> Vec<(CursorKey, u64)> {
        self.pending_cursors
            .iter()
            .filter(|(key, _)| key.0 == terminal && key.1 == generation)
            .map(|(key, (read, _))| (key.clone(), *read))
            .collect()
    }

    /// Store those cursors in one transaction, on a tick where the transcript
    /// did not grow.
    #[cfg(test)]
    fn flush_pending(&mut self, terminal: &str, generation: u64) -> Result<(), StoreError> {
        self.flush_pending_for(terminal, generation, &ProfileScope::Unscoped)
    }

    fn flush_pending_for(
        &mut self,
        terminal: &str,
        generation: u64,
        profile: &ProfileScope,
    ) -> Result<(), StoreError> {
        let moved = self.pending_for(terminal, generation);
        if moved.is_empty() {
            return Ok(());
        }
        let tx = self.connection.transaction()?;
        for (key, read) in &moved {
            store_cursor(&tx, key, *read)?;
        }
        profile.require_current()?;
        tx.commit()?;
        for (key, _) in moved {
            self.pending_cursors.remove(&key);
        }
        Ok(())
    }

    pub fn sync_claude_usage(
        &mut self,
        terminal: &str,
        state: &mut Generation,
        drain: bool,
    ) -> Result<(), StoreError> {
        self.sync_usage(terminal, state, drain.into())
    }

    pub(crate) fn finalize_claude_usage(
        &mut self,
        terminal: &str,
        state: &mut Generation,
        ended_at: Millis,
    ) -> Result<(), StoreError> {
        self.sync_usage(terminal, state, UsageRead::Exited(ended_at))
    }

    fn sync_usage(
        &mut self,
        terminal: &str,
        state: &mut Generation,
        mode: UsageRead,
    ) -> Result<(), StoreError> {
        let client = state.binding.client;
        if !state.profile.current() {
            self.discard_pending(terminal, state.generation);
            state.binding.session.resumable = false;
            set_unreadable(state, true);
            return Ok(());
        }
        if client == AccountClient::OpenCode2 {
            set_unreadable(state, false);
            return Ok(());
        }
        if state.binding.session.verification != AdapterVerification::Verified {
            if mode.flush() && client == AccountClient::Codex && !state.usage_ends.is_empty() {
                let drained = self.reconcile_observed_usage(terminal, state, mode, now())?;
                set_unreadable(state, drained.unreadable);
            }
            return Ok(());
        }
        let cursors = self.claude_cursor_paths(terminal, state.generation)?;
        let id = state.binding.session.id.as_deref().unwrap_or_default();
        let cached = cursors.iter().find(|path| {
            client == AccountClient::Codex
                || (Transcript::session_id_of(client, path) == Some(id)
                    && Transcript::session_path(path).as_ref() == Some(path))
        });
        let (discovered, mut unreadable) = match state.transcript() {
            Ok(Some(main)) if cached.is_none_or(|path| *path == main.path) => {
                // The mark says the Resume preflight will find the file, so it holds only for
                // a file under the root the preflight looks in.
                state.binding.session.resumable = state.resumes_from(&main);
                let (mut paths, failed) = match main.subagents(client) {
                    Ok(paths) => (paths, false),
                    Err(_) => (Vec::new(), true),
                };
                paths.push(main);
                (paths, failed)
            }
            Ok(None) => {
                state.binding.session.resumable = false;
                // Codex creates a new rollout when the first turn begins.
                (
                    Vec::new(),
                    client == AccountClient::Codex && cached.is_some(),
                )
            }
            Ok(Some(_)) | Err(_) => {
                state.binding.session.resumable = false;
                (Vec::new(), true)
            }
        };
        let mut observed = Vec::new();
        for transcript in discovered {
            if !state.profile.current() {
                break;
            }
            if let Ok(metadata) = fs::metadata(&transcript.path) {
                observed.push((transcript.path, metadata.len()));
            } else {
                unreadable = true;
            }
        }
        if !state.profile.current() {
            self.discard_pending(terminal, state.generation);
            state.binding.session.resumable = false;
            set_unreadable(state, true);
            return Ok(());
        }
        let before = state.usage_ends.clone();
        for (path, end) in observed {
            add_cursor(&self.connection, terminal, state.generation, &path, 0)?;
            state.usage_ends.insert(path, end);
        }
        let saved = if state.usage_ends != before {
            // A retry may only use a byte range observed while the generation owned the session.
            // A cursor left by an earlier tick rides in this transaction.
            self.save_claude_with_cursors(terminal, state, true)
        } else {
            // The transcript stopped growing: store what the last tick read.
            self.flush_pending_for(terminal, state.generation, &state.profile)
        };
        if matches!(&saved, Err(StoreError::Io(error)) if error.kind() == std::io::ErrorKind::PermissionDenied)
            && !state.profile.current()
        {
            state.usage_ends = before;
            self.discard_pending(terminal, state.generation);
            state.binding.session.resumable = false;
            set_unreadable(state, true);
            return Ok(());
        }
        saved?;
        let drained = self.reconcile_observed_usage(terminal, state, mode, now())?;
        set_unreadable(state, unreadable || drained.unreadable);
        // The last read of a generation has no hook to wait for.
        if !mode.flush() && state.compaction_hooks {
            self.follow_compactions(state, drained.compactions)?;
        }
        Ok(())
    }

    fn reconcile_observed_usage(
        &mut self,
        terminal: &str,
        state: &Generation,
        read: impl Into<UsageRead>,
        at: Millis,
    ) -> Result<Drained, StoreError> {
        let read = read.into();
        let paid = PaidReader::read(
            &self.connection,
            terminal,
            sqlite_integer(state.generation)?,
        )?;
        let ended_at = if read.flush() {
            Some(read.exit_time().unwrap_or(at))
        } else {
            paid.as_ref()
                .and(state.turn.end.as_ref())
                .and_then(|end| paid_turn_end(end.at, at))
        };
        let mode = if read.flush() || ended_at.is_none() {
            read
        } else {
            UsageRead::Flush
        };
        let mut drained = self.drain_observed_usage(terminal, state, mode)?;
        if let Some(at) = ended_at
            .filter(|_| paid.is_some() && state.profile.current() && !drained.waiting_for_paid_file)
        {
            drained.unreadable |= self.end_paid_snapshots(
                terminal,
                state.generation,
                at,
                (!read.flush()).then_some("main"),
            )?;
        }
        Ok(drained)
    }

    /// Pairs the compactions just read with their hooks. One without a hook left the role without
    /// its files (control.md 7.4).
    fn follow_compactions(&self, state: &mut Generation, rows: u32) -> Result<(), StoreError> {
        // Without the setting the core refuses the hook, and nothing was to come back.
        let rows = if rows > 0
            && self
                .role(&state.binding.role_id)?
                .is_some_and(|role| compaction::enabled(&role))
        {
            rows
        } else {
            0
        };
        if let Some(at) = compaction::rows_read(&mut state.compaction_half, rows, now()) {
            state.compaction_observed_at = Some(at);
            state.compaction_reread = Some(CompactionReread::Missed);
        }
        Ok(())
    }

    fn discard_pending(&mut self, terminal: &str, generation: u64) {
        self.pending_cursors
            .retain(|key, _| key.0 != terminal || key.1 != generation);
    }

    fn role_session(&self, terminal: &str) -> Result<Option<AdapterSession>, StoreError> {
        let session = self
            .connection
            .query_row(
                "SELECT r.session FROM roles r JOIN terminals t ON t.role_id = r.id
             WHERE t.id = ?1",
                [terminal],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten();
        session
            .map(|text| serde_json::from_str(&text).map_err(StoreError::from))
            .transpose()
    }

    fn claude_cursor_paths(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<Vec<PathBuf>, StoreError> {
        let mut query = self.connection.prepare(
            "SELECT path FROM adapter_cursors WHERE terminal_id = ?1 AND generation = ?2",
        )?;
        Ok(query
            .query_map(params![terminal, sqlite_integer(generation)?], |row| {
                row.get::<_, String>(0).map(PathBuf::from)
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn previous_claude_cursor(
        &self,
        terminal: &str,
        next: u64,
        path: &Path,
    ) -> Result<Option<u64>, StoreError> {
        self.connection
            .query_row(
                "SELECT MAX(c.generation) FROM adapter_cursors c
             JOIN generations g ON g.terminal_id = c.terminal_id AND g.n = c.generation
             WHERE c.terminal_id = ?1 AND c.generation < ?2 AND c.path = ?3
               AND CASE json_extract(g.launch, '$.adapter.binding.client')
                 WHEN 'codex' THEN EXISTS (
                   SELECT 1 FROM json_each(g.launch, '$.adapter.usage_ends') observed
                   WHERE observed.key = c.path
                 )
                 ELSE json_type(g.launch, '$.adapter.confirmation.Confirmed') = 'object'
               END",
                params![terminal, sqlite_integer(next)?, path_text(path)?],
                |row| row.get::<_, Option<i64>>(0),
            )?
            .map(unsigned)
            .transpose()
    }

    fn drain_observed_usage(
        &mut self,
        terminal: &str,
        state: &Generation,
        read: impl Into<UsageRead>,
    ) -> Result<Drained, StoreError> {
        let mode = read.into();
        let mut found = Drained::default();
        if !state.profile.current() {
            self.discard_pending(terminal, state.generation);
            found.unreadable = true;
            return Ok(found);
        }
        let client = state.binding.client;
        for (path, end) in &state.usage_ends {
            // A Codex rollout's filename can name a different id than its bound thread.
            let session_path;
            let id = if client == AccountClient::Codex {
                state.binding.session.id.as_deref()
            } else {
                session_path = Transcript::session_path(path);
                session_path
                    .as_deref()
                    .and_then(|path| Transcript::session_id_of(client, path))
            };
            let Some(id) = id else {
                continue;
            };
            let transcript = Transcript {
                path: path.clone(),
                session_id: id.into(),
            };
            let drained = self.drain_claude(terminal, state, &transcript, mode, *end)?;
            found.unreadable |= drained.unreadable;
            found.waiting_for_paid_file |= drained.waiting_for_paid_file;
            // A subagent compacts its own context, and `/clear` leaves the earlier session's file.
            if state.binding.session.id.as_deref() == Some(id)
                && Transcript::session_path(path).as_ref() == Some(path)
            {
                found.compactions += drained.compactions;
            }
        }
        Ok(found)
    }

    fn retry_claude_usage(
        &mut self,
        terminal: &str,
        generation: u64,
        ended_at: Option<Millis>,
    ) -> Result<(), StoreError> {
        let Some(mut state) = self.claude_generation(terminal, generation)? else {
            return Ok(());
        };
        // Codex saves an observed end only while the generation owns the verified thread.
        if !state.usage_ends.is_empty()
            && (state.binding.client == AccountClient::Codex
                || matches!(&state.confirmation, Some(Confirmation::Confirmed(_))))
        {
            let mode = ended_at.map_or(UsageRead::Flush, UsageRead::Exited);
            let drained = self.drain_observed_usage(terminal, &state, mode)?;
            let unreadable = drained.unreadable || state.transcript().is_err();
            let before = state.binding.notes.clone();
            set_unreadable(&mut state, unreadable);
            if state.binding.notes != before {
                self.save_claude(terminal, &state)?;
            }
        }
        Ok(())
    }

    pub(crate) fn read_recovered_turn_end(
        &self,
        terminal: &str,
        state: &mut Generation,
        ended_at: Millis,
    ) -> Result<(), StoreError> {
        let mut through = ended_at;
        if state.binding.client == AccountClient::Codex {
            // A successor can write to the same rollout. Its start closes this read's window.
            let successor: Option<Millis> = self.connection.query_row(
                "SELECT MIN(started_at) FROM generations WHERE terminal_id = ?1 AND n > ?2",
                params![terminal, sqlite_integer(state.generation)?],
                |row| row.get(0),
            )?;
            if let Some(started_at) = successor {
                through = through.min(started_at.saturating_sub(1));
            }
        }
        state.read_turn_end_through(through);
        Ok(())
    }

    pub(crate) fn recover_claude(&mut self) -> Result<(), StoreError> {
        let ended = {
            let mut query = self.connection.prepare(
                "SELECT terminal_id, n, ended_at FROM generations g
                 WHERE ended_at IS NOT NULL AND json_type(launch, '$.adapter') = 'object'
                   AND (json_extract(launch, '$.adapter.binding.state') <> 'ended' OR EXISTS (
                     SELECT 1 FROM adapter_cursors c
                     JOIN json_each(g.launch, '$.adapter.usage_ends') observed ON observed.key = c.path
                     WHERE c.terminal_id = g.terminal_id AND c.generation = g.n
                       AND c.read_bytes < observed.value
                   ) OR EXISTS (
                     SELECT 1 FROM spending_holds h WHERE h.terminal_id = g.terminal_id
                       AND h.generation = g.n AND h.unfinished_id IS NOT NULL
                       AND h.unresolved_at IS NULL
                   )) ORDER BY terminal_id, n",
            )?;
            query
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (terminal, generation, at) in ended {
            let generation = unsigned(generation)?;
            self.retry_claude_usage(&terminal, generation, Some(at))?;
            self.end_paid_snapshots(&terminal, generation, at, None)?;
            if let Some(mut state) = self.claude_generation(&terminal, generation)?
                && state.binding.state != crate::wire::agents::AdapterState::Ended
            {
                state.usage_incomplete = has_unobserved_usage(&state);
                let unreadable = state.binding.notes.contains(&AdapterNote::UsageUnreadable)
                    || state.transcript().is_err();
                set_unreadable(&mut state, unreadable);
                self.read_recovered_turn_end(&terminal, &mut state, at)?;
                // recovery.md: a generation settled after a power loss or a core
                // crash keeps the limit it held, as an orderly end records it,
                // before the adapter's end clears it.
                if state.profile.current()
                    && let Some(resets_at) = self.limit_at_end(&terminal, &state)?
                {
                    super::recovery::put_limit_mark(
                        &self.connection,
                        &terminal,
                        generation,
                        resets_at,
                        at,
                    )?;
                }
                state.end(at);
                self.save_claude(&terminal, &state)?;
            }
        }
        Ok(())
    }

    /// Each committed batch advances only past complete, readable records.
    ///
    /// A batch without usage records moves the cursor in memory only. It is
    /// stored with the next batch that counts usage, with the next save of the
    /// observed length, by `flush_pending` on the first tick without growth,
    /// at a final drain, or after `CURSOR_FLUSH` as a backstop. A crash before
    /// that rereads bytes that held no records, and records already counted
    /// are skipped by `usage_records` (adapters.md section 7, rules 4 and 5).
    fn drain_claude(
        &mut self,
        terminal: &str,
        state: &Generation,
        transcript: &Transcript,
        read: impl Into<UsageRead>,
        observed_end: u64,
    ) -> Result<Drained, StoreError> {
        let mode = read.into();
        let key = (
            terminal.to_owned(),
            state.generation,
            path_text(&transcript.path)?.to_owned(),
        );
        let result = self.read_claude_batches(&key, state, transcript, mode, observed_end);
        if !state.profile.current() {
            self.pending_cursors.remove(&key);
            return result.map(|_| Drained {
                unreadable: true,
                ..Drained::default()
            });
        }
        let flushed = self.flush_cursor(&key, mode.flush(), Instant::now());
        let drained = result?;
        flushed?;
        Ok(drained)
    }

    fn read_claude_batches(
        &mut self,
        key: &CursorKey,
        state: &Generation,
        transcript: &Transcript,
        mode: UsageRead,
        observed_end: u64,
    ) -> Result<Drained, StoreError> {
        let (terminal, generation, path) = (key.0.as_str(), key.1, key.2.as_str());
        let drain = mode.flush();
        let (cursor, boundary) = self.connection.query_row(
            "SELECT c.read_bytes, (SELECT MIN(boundary) FROM adapter_cursors
             WHERE terminal_id = c.terminal_id AND path = c.path AND generation > c.generation)
             FROM adapter_cursors c WHERE c.terminal_id = ?1 AND c.generation = ?2 AND c.path = ?3",
            params![terminal, sqlite_integer(generation)?, path],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?)),
        )?;
        let mut cursor = unsigned(cursor)?;
        if let Some((pending, _)) = self.pending_cursors.get(key) {
            cursor = cursor.max(*pending);
        }
        let end = boundary
            .map(unsigned)
            .transpose()?
            .map_or(observed_end, |b| b.min(observed_end));
        let mut paid = PaidReader::read(&self.connection, terminal, sqlite_integer(generation)?)?;
        let line = Line {
            terminal_id: terminal,
            generation: sqlite_integer(generation)?,
            id: if state.binding.client == AccountClient::Codex
                || Transcript::session_path(&transcript.path).as_ref() == Some(&transcript.path)
            {
                "main"
            } else {
                transcript
                    .path
                    .file_stem()
                    .and_then(|id| id.to_str())
                    .unwrap_or(path)
            },
        };
        let mut compactions = 0;
        let read = |unreadable, compactions| {
            Ok(Drained {
                unreadable,
                compactions,
                ..Drained::default()
            })
        };
        while cursor < end {
            if !state.profile.current() {
                return read(true, compactions);
            }
            let at = now();
            let batch = match transcript.batch_for(
                state.binding.client,
                cursor,
                Some(end),
                state.binding.model.as_deref(),
                at,
            ) {
                Ok(batch) => batch,
                Err(error) => {
                    if let Some(paid) = &mut paid {
                        let tx = self
                            .connection
                            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                        let final_failure = if let Some(ended_at) = mode.exit_time() {
                            spending::reader::unread(&tx, line, ended_at)?;
                            paid.clear_open_failure(&tx, line, path)?;
                            true
                        } else {
                            paid.failed_open(&tx, line, path, error.kind(), at)?
                        };
                        tx.commit()?;
                        return Ok(Drained {
                            unreadable: final_failure,
                            waiting_for_paid_file: !final_failure,
                            compactions,
                        });
                    }
                    return read(true, compactions);
                }
            };
            if !state.profile.current() {
                return read(true, compactions);
            }
            let unreadable = batch.unreadable || drain && batch.read_bytes < end && !batch.more;
            let mut changed_hours = Vec::new();
            let mut committed_cursor = false;
            let has_usage = batch.read_bytes != cursor && !batch.records.is_empty();
            let saw_file_again = paid
                .as_ref()
                .is_some_and(|paid| paid.had_open_failure(path));
            if has_usage || paid.is_some() && unreadable || saw_file_again {
                let tx = if paid.is_some() {
                    self.connection
                        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?
                } else {
                    self.connection.transaction()?
                };
                let (client, source) = match state.binding.client {
                    AccountClient::ClaudeCode => ("claude_code", "transcript"),
                    AccountClient::Codex => ("codex", "session_file"),
                    AccountClient::QwenCode => ("qwen_code", "session_file"),
                    AccountClient::Antigravity => ("antigravity", "session_file"),
                    AccountClient::OpenCode2 => {
                        return Err(StoreError::InvalidData(
                            "OpenCode usage requires the server adapter",
                        ));
                    }
                };
                for (index, record) in batch.records.into_iter().enumerate() {
                    if paid.is_some() && batch.unfinished.binary_search(&index).is_ok() {
                        spending::reader::record(&tx, line, &record, None, None, at)?;
                        continue;
                    }
                    if count_response(
                        &tx,
                        terminal,
                        generation,
                        state.binding.client,
                        client,
                        &transcript.session_id,
                        &transcript.session_id,
                        source,
                        &record,
                        at,
                        None,
                    )? {
                        changed_hours.push(record.hour);
                    }
                    if let Some(paid) = &paid {
                        let quote = paid.quote(&record)?;
                        if quote.next.is_none() {
                            spending::reader::unread(&tx, line, at)?;
                        }
                        let charge = ResponseCharge {
                            client,
                            session_id: &transcript.session_id,
                            record_id: &record.id,
                            amount_minor: quote.cents,
                            at: record.at,
                        };
                        spending::reader::record(
                            &tx,
                            line,
                            &record,
                            Some(&charge),
                            quote.next,
                            at,
                        )?;
                    }
                }
                if paid.is_some() && unreadable {
                    spending::reader::unread(&tx, line, mode.exit_time().unwrap_or(at))?;
                }
                if saw_file_again && let Some(paid) = &mut paid {
                    paid.clear_open_failure(&tx, line, path)?;
                }
                if !state.profile.current() {
                    tx.rollback()?;
                    return read(true, compactions);
                }
                if paid.is_some() || !changed_hours.is_empty() {
                    store_cursor(&tx, key, batch.read_bytes)?;
                    tx.commit()?;
                    if !changed_hours.is_empty() {
                        self.notify_usage_commit(terminal, generation, &changed_hours);
                    }
                    self.pending_cursors.remove(key);
                    committed_cursor = true;
                } else {
                    tx.rollback()?;
                }
            }
            if batch.read_bytes != cursor {
                if !committed_cursor {
                    self.pending_cursors
                        .entry(key.clone())
                        .and_modify(|(read, _)| *read = batch.read_bytes)
                        .or_insert_with(|| (batch.read_bytes, Instant::now()));
                }
                cursor = batch.read_bytes;
                compactions += batch.compactions;
            }
            if batch.unreadable || !drain || !batch.more {
                return read(batch.unreadable || (drain && cursor < end), compactions);
            }
        }
        read(cursor > end, compactions)
    }

    pub(crate) fn write_opencode_usage(
        &mut self,
        terminal: &str,
        generation: u64,
        session: &str,
        records: &[UsageRecord],
    ) -> Result<(), StoreError> {
        let client = AccountClient::OpenCode2;
        if self.role_generation_client(terminal, generation)?.flatten() != Some(client) {
            return Ok(());
        }
        let account = self
            .claude_account(terminal, generation)?
            .filter(|binding| binding.client == client);
        let local_model: Option<(String, String)> = self
            .connection
            .query_row(
                "SELECT json_extract(launch, '$.local_model.engine'),
                        json_extract(launch, '$.local_model.model')
                 FROM generations WHERE terminal_id = ?1 AND n = ?2
                   AND json_type(launch, '$.local_model.engine') = 'text'
                   AND json_type(launch, '$.local_model.model') = 'text'",
                params![terminal, sqlite_integer(generation)?],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if account.is_none() && local_model.is_none() {
            return Ok(());
        }
        let adapter = self.claude_generation(terminal, generation)?;
        if adapter
            .as_ref()
            .is_some_and(|state| !state.profile.current())
        {
            return Ok(());
        }
        // Vendor ids can recur in separate databases. The local launch without an account
        // has its own tab scope, which stays stable if that tab resumes the session.
        let ledger_session = match account {
            Some(account) => format!("{}:{session}", account.account_id),
            None => format!("local:{terminal}:{session}"),
        };
        let mut changed_hours = Vec::new();
        let tx = self.connection.transaction()?;
        for record in records {
            let local_engine = local_model
                .as_ref()
                .filter(|(engine, model)| engine != "unknown" && model == &record.model)
                .map(|(engine, _)| engine.as_str());
            if count_response(
                &tx,
                terminal,
                generation,
                client,
                client.slug(),
                session,
                &ledger_session,
                "session_file",
                record,
                now(),
                local_engine,
            )? {
                changed_hours.push(record.hour);
            }
        }
        if adapter
            .as_ref()
            .is_some_and(|state| !state.profile.current())
        {
            return Ok(());
        }
        tx.commit()?;
        self.notify_usage_commit(terminal, generation, &changed_hours);
        Ok(())
    }

    /// Tell the usage sink that buckets of the generation's project changed (usage.md 5.6).
    fn notify_usage_commit(&self, terminal: &str, generation: u64, hours: &[i64]) {
        let (Some(first_hour), Some(last_hour)) = (hours.iter().min(), hours.iter().max()) else {
            return;
        };
        if self.usage_sink.is_none() {
            return;
        }
        let Ok(generation) = sqlite_integer(generation) else {
            return;
        };
        let found = self.connection.query_row(
            "SELECT t.project_id, json_extract(g.launch, '$.account_id')
             FROM terminals t JOIN generations g ON g.terminal_id = t.id AND g.n = ?2
             WHERE t.id = ?1 AND t.project_id IS NOT NULL",
            params![terminal, generation],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        );
        if let Ok((project_id, account_id)) = found {
            self.notify_usage(super::usage::UsageCommit {
                project_id,
                first_hour: *first_hour,
                last_hour: *last_hour,
                account_id,
            });
        }
    }

    /// Store a cursor that moved without a counted record, when it is final or
    /// has waited `CURSOR_FLUSH` at `now`.
    fn flush_cursor(
        &mut self,
        key: &CursorKey,
        drain: bool,
        now: Instant,
    ) -> Result<(), StoreError> {
        let Some((read, since)) = self.pending_cursors.get(key).copied() else {
            return Ok(());
        };
        if !drain && now.saturating_duration_since(since) < CURSOR_FLUSH {
            return Ok(());
        }
        store_cursor(&self.connection, key, read)?;
        self.pending_cursors.remove(key);
        Ok(())
    }

    pub(crate) fn clean_claude_directory(&self, root: &Path, terminal: &str, generation: u64) {
        if uuid::Uuid::parse_str(terminal).is_err() {
            return;
        }
        let parent = root.join("agents").join(terminal);
        let dir = parent.join(generation.to_string());
        let _ = std::fs::remove_file(dir.join("control"));
        let _ = std::fs::remove_file(dir.join("control.tmp"));
        let _ = std::fs::remove_file(dir.join("claude-settings.json"));
        let _ = std::fs::remove_file(dir.join(crate::agents::folder_trust::QWEN_TRUST_FILE));
        let _ = std::fs::remove_file(dir.join("handover-note.md"));
        for file in crate::agents::antigravity::generated_files() {
            let _ = std::fs::remove_file(dir.join(file));
        }
        for file in crate::agents::opencode::generated_files() {
            let _ = std::fs::remove_file(dir.join(file));
        }
        let _ = std::fs::remove_dir(dir.join(crate::agents::opencode::TOOL_PLUGIN_DIR));
        for folder in crate::agents::antigravity::generated_dirs() {
            let _ = std::fs::remove_dir(dir.join(folder));
        }
        let _ = std::fs::remove_dir(dir);
        // A newer launch of the tab can read what they share, so that goes with the last folder.
        let used = std::fs::read_dir(&parent).is_ok_and(|mut entries| {
            entries.any(|entry| entry.is_ok_and(|entry| entry.path().is_dir()))
        });
        if !used {
            for file in crate::agents::opencode::SHARED_FILES {
                let _ = std::fs::remove_file(parent.join(file));
            }
        }
        let _ = std::fs::remove_dir(parent);
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "One canonical record is counted in the caller's transaction"
)]
fn count_response(
    tx: &rusqlite::Transaction<'_>,
    terminal: &str,
    generation: u64,
    account_client: AccountClient,
    client: &str,
    session: &str,
    ledger_session: &str,
    source: &str,
    record: &UsageRecord,
    at: i64,
    local_engine: Option<&str>,
) -> Result<bool, StoreError> {
    let inserted = tx.execute(
        "INSERT INTO usage_records (client, session_id, record_id, counted_at)
         VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO NOTHING",
        params![client, ledger_session, record.id, at],
    )?;
    if inserted != 0 {
        super::tasks::observe_vendor(tx, terminal, generation, account_client, &record.model)?;

        let tokens = &record.tokens;
        tx.execute(
            "INSERT INTO usage_buckets (terminal_id, generation, session_id, model, hour, project_id,
              role_id, client, account_id, input_tokens, cache_read_tokens, cache_write_tokens, output_tokens, source,
              reasoning_tokens, local_engine)
             SELECT ?1, ?2, ?3, ?4, ?5, t.project_id, t.role_id, ?6,
              CASE WHEN ?13 IS NULL THEN json_extract(g.launch, '$.account_id') END,
              ?7, ?8, ?9, ?10, ?11, ?12, ?13
             FROM terminals t JOIN generations g ON g.terminal_id = t.id AND g.n = ?2 WHERE t.id = ?1
             ON CONFLICT DO UPDATE SET input_tokens = input_tokens + excluded.input_tokens,
              cache_read_tokens = cache_read_tokens + excluded.cache_read_tokens,
              cache_write_tokens = cache_write_tokens + excluded.cache_write_tokens,
              output_tokens = output_tokens + excluded.output_tokens,
              reasoning_tokens = CASE WHEN excluded.reasoning_tokens IS NULL THEN reasoning_tokens
                ELSE coalesce(reasoning_tokens, 0) + excluded.reasoning_tokens END",
            params![terminal, sqlite_integer(generation)?, session, record.model, record.hour, client,
                sqlite_integer(tokens.input_tokens)?, sqlite_integer(tokens.cache_read_tokens)?, sqlite_integer(tokens.cache_write_tokens)?, sqlite_integer(tokens.output_tokens)?, source,
                tokens.reasoning_tokens.map(sqlite_integer).transpose()?, local_engine],
        )?;
        super::usage::count_task_usage(tx, terminal, generation, client, record)?;
    }
    Ok(inserted != 0)
}

fn has_unobserved_usage(state: &Generation) -> bool {
    if !state.profile.current() {
        return true;
    }
    let grew = |path: &Path| {
        let end = state.usage_ends.get(path).copied().unwrap_or_default();
        fs::metadata(path).is_ok_and(|metadata| metadata.is_file() && metadata.len() > end)
    };
    state.usage_ends.keys().any(|path| grew(path))
        || state.transcript().ok().flatten().is_some_and(|main| {
            grew(&main.path)
                || main
                    .subagents(state.binding.client)
                    .is_ok_and(|paths| paths.iter().any(|transcript| grew(&transcript.path)))
        })
}

fn paid_turn_end(ended_at: Millis, at: Millis) -> Option<Millis> {
    (at.saturating_sub(ended_at) >= spending::reader::READ_GRACE_MS).then_some(ended_at)
}

fn set_unreadable(state: &mut Generation, unreadable: bool) {
    state
        .binding
        .notes
        .retain(|note| *note != AdapterNote::UsageUnreadable);
    if unreadable || state.usage_incomplete {
        state.binding.notes.push(AdapterNote::UsageUnreadable);
    }
}

fn path_text(path: &Path) -> Result<&str, StoreError> {
    path.to_str().ok_or(StoreError::InvalidData(
        "Claude transcript path is not UTF-8",
    ))
}

/// Move a stored cursor forward to `read`. Never backward.
fn store_cursor(connection: &Connection, key: &CursorKey, read: u64) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE adapter_cursors SET read_bytes = ?4
         WHERE terminal_id = ?1 AND generation = ?2 AND path = ?3 AND read_bytes < ?4",
        params![key.0, sqlite_integer(key.1)?, key.2, sqlite_integer(read)?],
    )?;
    Ok(())
}

/// Register a transcript's cursor once. A cursor that exists is left alone and
/// costs a read, not a write.
fn add_cursor(
    connection: &Connection,
    terminal: &str,
    generation: u64,
    path: &Path,
    boundary: u64,
) -> Result<(), StoreError> {
    let generation = sqlite_integer(generation)?;
    let path = path_text(path)?;
    let known = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM adapter_cursors WHERE terminal_id = ?1 AND generation = ?2 AND path = ?3)",
        params![terminal, generation, path],
        |row| row.get::<_, bool>(0),
    )?;
    if known {
        return Ok(());
    }
    connection.execute(
        "INSERT INTO adapter_cursors (terminal_id, generation, path, boundary, read_bytes)
         VALUES (?1, ?2, ?3, ?4, ?4) ON CONFLICT DO NOTHING",
        params![terminal, generation, path, sqlite_integer(boundary)?],
    )?;
    Ok(())
}

/// Save the adapter and its role as part of the caller's transaction.
pub(super) fn put_adapter_state(
    connection: &Connection,
    terminal: &str,
    state: &Generation,
) -> Result<(), StoreError> {
    let write = AdapterWrite::read(connection, terminal, state)?;
    if write.changed() {
        write.write_to(connection, terminal, state)?;
    }
    Ok(())
}

struct AdapterWrite {
    generation: i64,
    adapter: String,
    stored: Option<bool>,
    role: Option<RoleUpdate>,
}

impl AdapterWrite {
    fn read(
        connection: &Connection,
        terminal: &str,
        state: &Generation,
    ) -> Result<Self, StoreError> {
        let adapter = serde_json::to_string(state)?;
        let generation = sqlite_integer(state.generation)?;
        let stored = connection
            .query_row(
                "SELECT json_extract(launch, '$.adapter') IS json(?3) FROM generations
                 WHERE terminal_id = ?1 AND n = ?2",
                params![terminal, generation, adapter],
                |row| row.get(0),
            )
            .optional()?;
        let role = role_values(connection, terminal, state)?
            .and_then(|(role, unchanged)| (!unchanged).then_some(role));
        Ok(Self {
            generation,
            adapter,
            stored,
            role,
        })
    }

    fn changed(&self) -> bool {
        self.stored == Some(false) || self.role.is_some()
    }

    fn write_to(
        self,
        connection: &Connection,
        terminal: &str,
        state: &Generation,
    ) -> Result<(), StoreError> {
        if self.stored != Some(true) {
            connection.execute(
                "UPDATE generations SET launch = json_set(launch, '$.adapter', json(?3)) WHERE terminal_id = ?1 AND n = ?2",
                params![terminal, self.generation, self.adapter],
            )?;
            if state.binding.session.verification == AdapterVerification::Verified {
                super::pick::follow_session(connection, terminal, state.generation, now())?;
                if state.binding.state != AdapterState::Ended {
                    super::person_stop::verified_handover(connection, terminal, self.generation)?;
                }
            }
        }
        if let Some(role) = self.role {
            role.write(connection)?;
        }
        Ok(())
    }
}

/// A change to the role row that follows an adapter save.
struct RoleUpdate {
    id: String,
    session: String,
    state: String,
    history: String,
    state_since: Option<i64>,
}

impl RoleUpdate {
    fn write(&self, connection: &Connection) -> Result<(), StoreError> {
        connection.execute(
            "UPDATE roles SET session = ?2, state = ?3, updated_at = ?4, history = ?5, state_since = ?6
             WHERE id = ?1 AND removed_at IS NULL",
            params![
                self.id,
                self.session,
                self.state,
                now(),
                self.history,
                self.state_since
            ],
        )?;
        Ok(())
    }
}

/// Whether an earlier generation of the terminal began this session with a message and ended
/// before the client's first report, with no session to go back to.
fn ended_unreported(
    connection: &Connection,
    terminal: &str,
    session: &AdapterSession,
) -> Result<bool, StoreError> {
    Ok(connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM generations WHERE terminal_id = ?1
           AND json_extract(launch, '$.adapter.ended_unreported') = 1
           AND json_extract(launch, '$.adapter.binding.session.id') = ?2)",
        params![terminal, session.id],
        |row| row.get(0),
    )?)
}

/// The values an adapter save gives the terminal's live role, and whether the
/// row already holds them. `None` when the terminal has no live role.
fn role_values(
    connection: &Connection,
    terminal: &str,
    state: &Generation,
) -> Result<Option<(RoleUpdate, bool)>, StoreError> {
    let binding = &state.binding;
    let prior = connection.query_row(
        "SELECT r.session, r.history, r.state, r.state_since FROM roles r JOIN terminals t ON t.role_id = r.id
         WHERE t.id = ?1 AND t.generation = ?2 AND r.removed_at IS NULL",
        params![terminal, sqlite_integer(state.generation)?],
        |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<i64>>(3)?,
            ))
        },
    ).optional()?;
    let Some((previous, stored_history, stored_state, stored_since)) = prior else {
        return Ok(None);
    };
    let mut history: Vec<AdapterSession> = serde_json::from_str(&stored_history)?;
    history.retain(|session| session.id != binding.session.id);
    if let Some(previous) = &previous {
        let mut previous: AdapterSession = serde_json::from_str(previous)?;
        if previous.id != binding.session.id
            && previous.verification == AdapterVerification::Pending
            && (state.ended_unreported || ended_unreported(connection, terminal, &previous)?)
        {
            // Nothing will confirm this session any more, and only the history still names it.
            previous.verification = AdapterVerification::Unverified;
        }
        if previous.id.is_some()
            && previous.id != binding.session.id
            && previous.verification != AdapterVerification::Pending
        {
            history.insert(0, previous);
            history.truncate(20);
        }
    }
    let state_name = serde_json::to_value(binding.state)?;
    let update = RoleUpdate {
        id: binding.role_id.clone(),
        session: serde_json::to_string(&binding.session)?,
        state: state_name.as_str().unwrap_or_default().to_owned(),
        history: serde_json::to_string(&history)?,
        state_since: chrono::DateTime::parse_from_rfc3339(&binding.state_since)
            .ok()
            .map(|at| at.timestamp_millis()),
    };
    let unchanged = previous.as_deref() == Some(update.session.as_str())
        && stored_history == update.history
        && stored_state == update.state
        && stored_since == update.state_since;
    Ok(Some((update, unchanged)))
}

/// Write trimming (ADE-81): a state that is already stored writes nothing and a
/// changed one writes once.
#[cfg(test)]
mod tests {
    mod spending_reader;

    use std::io::Write;

    use ade_platform::{
        Containment, InstanceGuard, Platform, ProcessIdentity, RecordedTree,
        fake::{self, FakeConfig},
    };
    use tempfile::TempDir;

    use super::*;
    use crate::{
        supervisor::timestamp,
        wire::agents::{AccountClient, AdapterBinding, AdapterState},
    };

    const TERMINAL: &str = "terminal-1";
    const ROLE: &str = "role-1";
    const SESSION: &str = "7f3c1f6e-8c1d-4f0e-9a52-2f2f4f0b8f11";

    #[test]
    fn unknown_billing_keeps_an_undated_stop_until_a_key_is_known() {
        use crate::{
            pty::synthetic_account,
            store::Change,
            wire::accounts::{AccountKind, Payer, SignInState},
        };

        let mut fixture = fixture();
        let client = AccountClient::ClaudeCode;
        let home = fixture._platform.paths.home().join(client.plain_home());
        fs::create_dir_all(&home).unwrap();
        let mut account =
            synthetic_account(fixture._platform.paths.as_ref(), "claude", &home, client, 0);
        account.account.sign_in.state = SignInState::Unknown;
        account.account.sign_in.method = None;
        assert_eq!(account.account.payer(), Payer::Untold);
        fixture
            .store
            .apply(&[Change::PutAccount(&account)])
            .unwrap();

        let mut state = generation();
        state.binding.session.verification = AdapterVerification::Verified;
        state.binding.state = AdapterState::AtLimit;
        state.binding.state_since = timestamp(2_000);
        let binding = state.binding.session.clone();
        let launch = serde_json::json!({
            "account_id": &account.account.id, "client": client, "resolved_by": "explicit",
            "adapter_version": client.definition().adapter.version(), "adapter": state,
        });
        fixture
            .store
            .connection
            .execute(
                "UPDATE generations SET launch = ?1 WHERE terminal_id = ?2 AND n = 1",
                params![launch.to_string(), TERMINAL],
            )
            .unwrap();
        let carried = |store: &Store| {
            store
                .limit_left_by_session(TERMINAL, 2, &binding, Some("claude"))
                .unwrap()
        };
        assert_eq!(carried(&fixture.store).unwrap().resets_at, None);

        account.account.sign_in.method = Some("api_key".into());
        assert_eq!(account.account.payer(), Payer::Key);
        fixture
            .store
            .apply(&[Change::PutAccount(&account)])
            .unwrap();
        assert!(carried(&fixture.store).is_none());

        account.account.sign_in.method = None;
        for kind in [AccountKind::ApiKey, AccountKind::Prepaid] {
            account.account.kind = kind;
            fixture
                .store
                .apply(&[Change::PutAccount(&account)])
                .unwrap();
            assert!(carried(&fixture.store).is_none(), "{kind:?}");
        }
    }

    #[test]
    fn antigravity_keeps_the_date_from_a_full_reading_asked_before_the_stop() {
        use crate::{
            accounts::limits::Policy,
            pty::synthetic_account,
            store::Change,
            wire::accounts::{AccountLimitWindow, LimitSource},
        };

        let mut fixture = fixture();
        let client = AccountClient::Antigravity;
        let home = fixture._platform.paths.home().join(client.plain_home());
        fs::create_dir_all(&home).unwrap();
        let mut account =
            synthetic_account(fixture._platform.paths.as_ref(), "agy", &home, client, 0);
        fixture
            .store
            .apply(&[Change::PutAccount(&account)])
            .unwrap();

        let mut state = generation();
        state.binding.client = client;
        state.binding.session.client = client;
        state.binding.session.verification = AdapterVerification::Verified;
        state.binding.state = AdapterState::AtLimit;
        state.binding.state_since = timestamp(2_000);
        let launch = serde_json::json!({
            "account_id": &account.account.id, "client": client, "resolved_by": "explicit",
            "adapter_version": client.definition().adapter.version(), "adapter": state,
        });
        fixture
            .store
            .connection
            .execute(
                "UPDATE generations SET launch = ?1 WHERE terminal_id = ?2 AND n = 1",
                params![launch.to_string(), TERMINAL],
            )
            .unwrap();
        let binding = serde_json::from_value::<Generation>(launch["adapter"].clone())
            .unwrap()
            .binding
            .session;
        let reading = |used, sampled| {
            Policy::default().reading(
                LimitSource::AgyUsage,
                vec![AccountLimitWindow {
                    name: "primary".into(),
                    model: None,
                    used_percent: Some(serde_json::Number::from(used)),
                    resets_at: Some(timestamp(60_000)),
                    window_minutes: None,
                    reached: used == 100_u32,
                }],
                true,
                sampled,
            )
        };
        let limit = |store: &Store| {
            store
                .limit_left_by_session(TERMINAL, 2, &binding, Some("agy"))
                .unwrap()
        };
        assert_eq!(limit(&fixture.store).unwrap().resets_at, None);
        fixture
            .store
            .save_limit_answer(&mut account, reading(100, 2_100), None, 1_900, 2_100)
            .unwrap();
        assert_eq!(limit(&fixture.store).unwrap().resets_at, Some(60_000));

        // A newer question began before the full answer had come. The two overlap, so the used-up
        // window stays with its date.
        fixture
            .store
            .save_limit_answer(&mut account, reading(20, 2_200), None, 1_950, 2_200)
            .unwrap();
        assert_eq!(limit(&fixture.store).unwrap().resets_at, Some(60_000));
        fixture
            .store
            .save_limit_answer(&mut account, reading(20, 2_300), None, 2_250, 2_300)
            .unwrap();
        assert!(limit(&fixture.store).is_none());
    }

    /// The clock was set back while the question that brought the used-up window was under way, so
    /// its reading lies ahead of the clock. Room asked for before that question still proves nothing.
    #[test]
    fn a_used_up_window_ahead_of_the_clock_gives_way_only_to_a_later_question() {
        use crate::{
            accounts::limits::Policy,
            pty::synthetic_account,
            store::Change,
            wire::accounts::{AccountLimitWindow, LimitSource},
        };

        const AT: Millis = 2_000;
        let mut fixture = fixture();
        let client = AccountClient::Codex;
        let home = fixture._platform.paths.home().join(client.plain_home());
        fs::create_dir_all(&home).unwrap();
        let mut account =
            synthetic_account(fixture._platform.paths.as_ref(), "codex", &home, client, 0);
        let store = &mut fixture.store;
        store.apply(&[Change::PutAccount(&account)]).unwrap();
        let reading = |used, sampled| {
            Policy::default().reading(
                LimitSource::CodexAppServer,
                vec![AccountLimitWindow {
                    name: "primary".into(),
                    model: None,
                    used_percent: Some(serde_json::Number::from(used)),
                    resets_at: Some(timestamp(60_000)),
                    window_minutes: None,
                    reached: used == 100_u32,
                }],
                true,
                sampled,
            )
        };
        let stored = |store: &Store| store.account("codex").unwrap().unwrap().account.limits;

        let full = reading(100, AT + 12);
        store
            .save_limit_answer(&mut account, full.clone(), None, AT + 9, AT + 12)
            .unwrap();
        store
            .save_limit_answer(&mut account, reading(20, AT + 11), None, AT + 8, AT + 11)
            .unwrap();
        assert_eq!(
            stored(store),
            Some(full),
            "room from an earlier question took the place of the used-up window"
        );
        let room = reading(20, AT + 14);
        store
            .save_limit_answer(&mut account, room.clone(), None, AT + 13, AT + 14)
            .unwrap();
        assert_eq!(
            stored(store),
            Some(room),
            "a later question did not open it"
        );
    }

    #[test]
    fn claude_full_window_dates_only_a_stop_inside_the_window() {
        use crate::{
            accounts::limits::Policy,
            pty::synthetic_account,
            store::Change,
            wire::accounts::{AccountLimitWindow, LimitSource},
        };

        let mut fixture = fixture();
        let client = AccountClient::ClaudeCode;
        let home = fixture._platform.paths.home().join(client.plain_home());
        fs::create_dir_all(&home).unwrap();
        let mut account =
            synthetic_account(fixture._platform.paths.as_ref(), "claude", &home, client, 0);
        let store = &mut fixture.store;
        store.apply(&[Change::PutAccount(&account)]).unwrap();
        let mut state = generation();
        state.binding.session.verification = AdapterVerification::Verified;
        state.binding.state = AdapterState::AtLimit;
        let since = 2_000;
        state.binding.state_since = timestamp(since);
        let launch = serde_json::json!({
            "account_id": &account.account.id, "client": client, "resolved_by": "explicit",
            "adapter_version": client.definition().adapter.version(), "adapter": &state,
        });
        store
            .connection
            .execute(
                "UPDATE generations SET launch = ?1 WHERE terminal_id = ?2 AND n = 1",
                params![launch.to_string(), TERMINAL],
            )
            .unwrap();
        let reading = |used, sample, reset| {
            Policy::default().reading(
                LimitSource::ClaudeUsageCommand,
                vec![AccountLimitWindow {
                    name: "five_hour".into(),
                    model: None,
                    used_percent: Some(serde_json::Number::from(used)),
                    resets_at: Some(timestamp(reset)),
                    window_minutes: Some(300),
                    reached: used == 100_u32,
                }],
                true,
                sample,
            )
        };
        for (sample, reset, expected) in [
            (1_000, 1_500, None),
            (1_000, since, None),
            (1_000, 5_000, Some(5_000)),
            (2_500, 2_400, None),
            (2_500, 5_000, Some(5_000)),
        ] {
            store
                .save_limit_answer(
                    &mut account,
                    reading(100, sample, reset),
                    None,
                    sample,
                    6_000,
                )
                .unwrap();
            let carried = store
                .limit_left_by_session(TERMINAL, 2, &state.binding.session, Some("claude"))
                .unwrap()
                .expect("a full reading does not lift the stop");
            assert_eq!(
                carried.resets_at, expected,
                "sample {sample}, reset {reset}"
            );
            assert_eq!(
                store.undated_limit(TERMINAL, 1).unwrap().is_some(),
                expected.is_none()
            );
        }

        store.mark_stop(TERMINAL, 1, "owner", 3_000).unwrap();
        store
            .remember_live_limit_reset(TERMINAL, 1, since, 5_000)
            .unwrap();
        let live_mark = store.recovery_mark(TERMINAL, 1).unwrap();
        assert_eq!(live_mark.stop.as_deref(), Some("owner"));
        assert!(!live_mark.at_limit);
        assert_eq!(live_mark.resets_at, None);
        store.mark_stop(TERMINAL, 1, "another stop", 4_000).unwrap();
        store
            .save_limit_answer(&mut account, reading(20, 5_500, 9_000), None, 5_500, 6_000)
            .unwrap();
        assert_eq!(
            store.limit_at_end(TERMINAL, &state).unwrap(),
            Some(Some(5_000))
        );

        state.binding.state_since = timestamp(5_600);
        assert_eq!(store.limit_at_end(TERMINAL, &state).unwrap(), Some(None));
        super::super::recovery::put_limit_mark(&store.connection, TERMINAL, 1, None, 6_000)
            .unwrap();
        let ended_mark = store.recovery_mark(TERMINAL, 1).unwrap();
        assert!(ended_mark.at_limit);
        assert_eq!(ended_mark.resets_at, None);
    }

    /// Qwen Code and Antigravity report how a turn ended and not that it began. The last turn of the
    /// session says whether its stop stands, and a generation without one leaves it as it was.
    #[test]
    fn a_stop_goes_by_the_last_turn_of_a_client_that_names_only_its_end() {
        use crate::{
            agents::turn_end::{Named, TurnOutcome},
            pty::synthetic_account,
            store::Change,
        };

        for client in [AccountClient::QwenCode, AccountClient::Antigravity] {
            let mut fixture = fixture();
            let home = fixture._platform.paths.home().join(client.plain_home());
            fs::create_dir_all(&home).unwrap();
            let account =
                synthetic_account(fixture._platform.paths.as_ref(), "one", &home, client, 0);
            let put = Change::PutAccount(&account);
            fixture.store.apply(&[put]).unwrap();
            let store = &fixture.store;
            let stop = CarriedLimit {
                generation: 1,
                since: 2_000,
                resets_at: None,
                by_person: false,
            };
            // An ended generation: the state it ended in, the end of its turn, what it took over.
            let saves = |n: u64, ended_in, turn: Option<(i64, TurnOutcome)>, carried| {
                let mut state = generation();
                state.generation = n;
                state.binding.client = client;
                state.binding.session.client = client;
                state.binding.session.verification = AdapterVerification::Verified;
                state.binding.state = AdapterState::Ended;
                state.ended_in = Some(ended_in);
                state.carried_limit = carried;
                if let Some((at, outcome)) = turn {
                    let named = Named::default();
                    state.turn.ended_by_client(at, outcome, None, named, false);
                }
                assert!(!state.began_turn(), "{client:?} names a start");
                let launch = serde_json::json!({
                    "account_id": &account.account.id, "client": client, "resolved_by": "explicit",
                    "adapter_version": client.definition().adapter.version(), "adapter": state,
                });
                let row = "INSERT OR REPLACE INTO generations (terminal_id, n, state, boot,
                       unit_kind, cwd_canonical, core_instance, started_at, ended_at, end_reason,
                       launch)
                     VALUES (?1, ?2, 'ended', 'boot', 'session', '/', 'core', 0, 9000, 'exited', ?3)";
                let n = sqlite_integer(n).unwrap();
                let values = params![TERMINAL, n, launch.to_string()];
                store.connection.execute(row, values).unwrap();
                state.binding.session
            };
            let stands = |generation, binding: &AdapterSession| {
                store
                    .limit_left_by_session(TERMINAL, generation, binding, Some("one"))
                    .unwrap()
            };
            let failed = Some((2_000, TurnOutcome::Failed));
            let session = saves(1, AdapterState::AtLimit, failed, None);
            assert_eq!(stands(2, &session), Some(stop.clone()), "{client:?}");
            for carried in [None, Some(stop.clone())] {
                saves(2, AdapterState::AtLimit, None, carried.clone());
                let left = stands(3, &session);
                assert_eq!(left, Some(stop.clone()), "{client:?} had no turn since");
                let done = Some((3_000, TurnOutcome::Done));
                saves(2, AdapterState::WaitingInput, done, carried);
                let left = stands(3, &session);
                assert_eq!(left, None, "{client:?} had a good turn since");
            }
            let again = Some((4_000, TurnOutcome::Failed));
            saves(3, AdapterState::AtLimit, again, None);
            let left = stands(4, &session).map(|limit| (limit.generation, limit.since));
            assert_eq!(left, Some((3, 4_000)), "{client:?} came to a new stop");
        }
    }

    const CLIENTS: [AccountClient; 5] = [
        AccountClient::ClaudeCode,
        AccountClient::Codex,
        AccountClient::QwenCode,
        AccountClient::Antigravity,
        AccountClient::OpenCode2,
    ];

    /// One agent of an account, whose generations are written as the adapters leave them.
    struct Stops {
        fixture: Fixture,
        client: AccountClient,
    }

    impl Stops {
        const AGENT: &'static str = "0197f5a0-0000-7000-8000-000000000001";

        fn new(client: AccountClient) -> Self {
            let mut fixture = fixture();
            let home = fixture._platform.paths.home().join(client.plain_home());
            fs::create_dir_all(&home).unwrap();
            let paths = fixture._platform.paths.as_ref();
            let account = crate::pty::synthetic_account(paths, "one", &home, client, 0);
            let put = crate::store::Change::PutAccount(&account);
            fixture.store.apply(&[put]).unwrap();
            let home = fixture._platform.paths.home().join("two");
            fs::create_dir_all(&home).unwrap();
            let paths = fixture._platform.paths.as_ref();
            let account = crate::pty::synthetic_account(paths, "two", &home, client, 0);
            let put = crate::store::Change::PutAccount(&account);
            fixture.store.apply(&[put]).unwrap();
            Self { fixture, client }
        }

        /// A generation that began at `from` and works, unless it ended at `ended`.
        fn saves(
            &self,
            n: u64,
            times: (Millis, Option<Millis>),
            change: impl FnOnce(&mut Generation),
        ) {
            self.saves_in((Self::AGENT, "one"), n, times, change);
        }

        /// The same in this tab and on this account.
        fn saves_in(
            &self,
            (tab, account): (&str, &str),
            n: u64,
            (from, ended): (Millis, Option<Millis>),
            change: impl FnOnce(&mut Generation),
        ) {
            let mut state = generation();
            state.generation = n;
            state.binding.client = self.client;
            state.binding.session.client = self.client;
            state.binding.session.verification = AdapterVerification::Verified;
            state.binding.session.bound_at = Some(Some(timestamp(from)));
            change(&mut state);
            if ended.is_some() {
                state.ended_in = Some(state.binding.state);
                state.ended_at_limit_since = (state.binding.state == AdapterState::AtLimit)
                    .then(|| {
                        crate::wire::accounts::parse_limit_timestamp(&state.binding.state_since)
                    })
                    .flatten();
                state.binding.state = AdapterState::Ended;
            }
            let launch = serde_json::json!({
                "account_id": account, "client": self.client, "resolved_by": "explicit",
                "adapter_version": self.client.definition().adapter.version(), "adapter": state,
            });
            let row = "INSERT OR REPLACE INTO generations (terminal_id, n, state, boot, unit_kind,
                   cwd_canonical, core_instance, started_at, ended_at, end_reason, launch)
                 VALUES (?1, ?2, ?3, 'boot', 'session', '/', 'core', ?4, ?5, ?6, ?7)";
            let (word, reason) = if ended.is_some() {
                ("ended", Some("exited"))
            } else {
                ("running", None)
            };
            let n = sqlite_integer(n).unwrap();
            let values = params![tab, n, word, from, ended, reason, launch.to_string()];
            self.fixture.store.connection.execute(row, values).unwrap();
        }

        fn stands(&self, at: Millis) -> bool {
            let store = &self.fixture.store;
            store.newest_limit_stop("one", None, at).unwrap().is_some()
        }
    }

    fn write_codex_stop_rollout(home: &Path, rows: &[(Millis, serde_json::Value)]) {
        let sessions = home.join("sessions/2026/12/11");
        fs::create_dir_all(&sessions).unwrap();
        let path = sessions.join(format!("rollout-2026-12-11T00-00-00-{SESSION}.jsonl"));
        let meta = serde_json::json!({"type": "session_meta", "payload": {"id": SESSION}});
        let mut file = fs::File::create(path).unwrap();
        writeln!(file, "{meta}").unwrap();
        for (at, payload) in rows {
            let row = serde_json::json!({
                "type": "event_msg", "timestamp": timestamp(*at), "payload": payload,
            });
            writeln!(file, "{row}").unwrap();
        }
    }

    fn codex_quota_completion() -> serde_json::Value {
        serde_json::json!({
            "type": "task_complete", "turn_id": "cut",
            "error": {"codex_error_info": "usage_limit_exceeded"},
        })
    }

    #[test]
    fn a_codex_stop_before_the_next_turn_still_holds_its_account() {
        use crate::agents::codex_binding::follow_rollout;
        use serde_json::json;

        let mut stops = Stops::new(AccountClient::Codex);
        let home = stops
            .fixture
            ._platform
            .paths
            .home()
            .join(AccountClient::Codex.plain_home());
        let other_home = stops.fixture._platform.paths.home().join("two");
        let paths = stops.fixture._platform.paths.clone();
        stops.fixture.store.set_profile_paths(paths);
        stops.saves(1, (1_000, None), |state| state.home.clone_from(&home));
        let store = &mut stops.fixture.store;
        let mut state = store.claude_generation(Stops::AGENT, 1).unwrap().unwrap();
        assert!(state.profile.current());

        // One observation sees all of these records. The next turn starts 50 ms after the stop.
        let mut rows = vec![
            (1_010, json!({"type": "task_started", "turn_id": "before"})),
            (1_020, json!({"type": "task_complete", "turn_id": "before"})),
            (1_050, json!({"type": "task_started", "turn_id": "cut"})),
            (1_100, codex_quota_completion()),
            (1_150, json!({"type": "task_started", "turn_id": "next"})),
        ];
        write_codex_stop_rollout(&home, &rows);
        follow_rollout(&mut state, 1_250);
        assert_eq!(state.binding.state, AdapterState::Running);
        assert_eq!(state.ended_well_at(), Some(1_020));
        store.save_claude(Stops::AGENT, &state).unwrap();

        assert_eq!(
            store
                .newest_limit_stop("one", None, 1_250)
                .unwrap()
                .map(|stop| (stop.is_of(Stops::AGENT), stop.since)),
            Some((true, 1_100)),
            "the running turn hid the stop from the account's launch gate"
        );

        // The same session id succeeds under a different account, in that account's home.
        write_codex_stop_rollout(
            &other_home,
            &[
                (1_310, json!({"type": "task_started", "turn_id": "other"})),
                (1_320, json!({"type": "task_complete", "turn_id": "other"})),
            ],
        );
        stops.saves_in((TERMINAL, "two"), 1, (1_300, None), |other| {
            other.home = other_home;
            follow_rollout(other, 1_350);
            assert_eq!(other.ended_well_at(), Some(1_320));
        });
        assert!(stops.stands(1_350));
        let store = &mut stops.fixture.store;
        assert!(
            store
                .newest_limit_stop("two", None, 1_350)
                .unwrap()
                .is_none()
        );

        rows.push((1_360, json!({"type": "turn_aborted", "turn_id": "next"})));
        write_codex_stop_rollout(&home, &rows);
        follow_rollout(&mut state, 1_400);
        store.save_claude(Stops::AGENT, &state).unwrap();
        assert!(stops.stands(1_400), "an abort ended the stop");

        rows.extend([
            (1_410, json!({"type": "task_started", "turn_id": "good"})),
            (1_420, json!({"type": "task_complete", "turn_id": "good"})),
        ]);
        write_codex_stop_rollout(&home, &rows);
        follow_rollout(&mut state, 1_450);
        assert_eq!(state.ended_well_at(), Some(1_420));
        let store = &mut stops.fixture.store;
        store.save_claude(Stops::AGENT, &state).unwrap();
        assert!(!stops.stands(1_450), "a later good turn left the stop");
    }

    #[test]
    fn one_codex_read_of_a_stop_and_a_later_good_end_leaves_no_hold() {
        use crate::agents::codex_binding::follow_rollout;
        use serde_json::json;

        let mut stops = Stops::new(AccountClient::Codex);
        let paths = stops.fixture._platform.paths.clone();
        let home = paths.home().join(AccountClient::Codex.plain_home());
        stops.fixture.store.set_profile_paths(paths);
        stops.saves(1, (1_000, None), |state| state.home.clone_from(&home));
        let store = &mut stops.fixture.store;
        let mut state = store.claude_generation(Stops::AGENT, 1).unwrap().unwrap();
        assert!(state.profile.current());

        // The first look sees both the stop and a subsequent successful turn in this account's rollout.
        write_codex_stop_rollout(
            &home,
            &[
                (1_010, json!({"type": "task_started", "turn_id": "cut"})),
                (1_100, codex_quota_completion()),
                (1_150, json!({"type": "task_started", "turn_id": "good"})),
                (1_180, json!({"type": "task_complete", "turn_id": "good"})),
            ],
        );
        follow_rollout(&mut state, 1_250);
        assert_eq!(state.binding.state, AdapterState::WaitingInput);
        assert_eq!(state.ended_well_at(), Some(1_180));
        store.save_claude(Stops::AGENT, &state).unwrap();
        assert!(
            !stops.stands(1_250),
            "a later good end in the same read left a hold"
        );
    }

    #[test]
    fn codex_limit_written_during_a_core_crash_is_recovered_once() {
        use serde_json::json;

        let mut stops = Stops::new(AccountClient::Codex);
        let home = stops
            .fixture
            ._platform
            .paths
            .home()
            .join(AccountClient::Codex.plain_home());
        let paths = stops.fixture._platform.paths.clone();
        stops.fixture.store.set_profile_paths(paths);
        stops.saves(1, (1_000, None), |state| {
            state.home.clone_from(&home);
            state.binding.state = AdapterState::Running;
            state.binding.state_since = timestamp(1_010);
        });
        // The surviving client writes at 1_120, after the core's saved observation at 1_010.
        write_codex_stop_rollout(
            &home,
            &[
                (1_010, json!({"type": "task_started", "turn_id": "cut"})),
                (1_120, codex_quota_completion()),
            ],
        );
        let store = &mut stops.fixture.store;
        // The input to recover_claude after recover_generations has settled the process row.
        assert_eq!(
            store.connection.execute(
                "UPDATE generations
                 SET state = 'ended', ended_at = 1400, end_reason = 'core_crash', survivors = 'possible'
                 WHERE terminal_id = ?1 AND n = 1",
                [Stops::AGENT],
            ).unwrap(),
            1
        );

        for _ in 0..2 {
            store.recover_claude().unwrap();
            let recovered = store.claude_generation(Stops::AGENT, 1).unwrap().unwrap();
            assert_eq!(recovered.binding.state, AdapterState::Ended);
            assert_eq!(
                recovered
                    .turn
                    .end
                    .as_ref()
                    .and_then(|end| end.code.as_deref()),
                Some("usage_limit_exceeded")
            );
            assert_eq!(
                store
                    .newest_limit_stop("one", None, 1_500)
                    .unwrap()
                    .map(|stop| (stop.is_of(Stops::AGENT), stop.since)),
                Some((true, 1_120)),
                "restart lost the surviving client's written stop"
            );
            assert!(store.recovery_mark(Stops::AGENT, 1).unwrap().at_limit);
            assert!(
                store
                    .newest_limit_stop("two", None, 1_500)
                    .unwrap()
                    .is_none()
            );
        }
    }

    #[test]
    fn a_codex_stop_in_an_ordinary_terminal_does_not_hold_the_account() {
        let mut stops = Stops::new(AccountClient::Codex);
        let home = stops
            .fixture
            ._platform
            .paths
            .home()
            .join(AccountClient::Codex.plain_home());
        write_codex_stop_rollout(&home, &[(1_120, codex_quota_completion())]);
        let store = &mut stops.fixture.store;
        // The normal terminal has a process generation, with no account launch or adapter.
        store
            .connection
            .execute("UPDATE terminals SET role_id = NULL", [])
            .unwrap();
        store
            .connection
            .execute(
                "UPDATE generations SET state = 'ended', ended_at = 1400, end_reason = 'core_crash'
             WHERE terminal_id = ?1",
                [TERMINAL],
            )
            .unwrap();

        store.recover_claude().unwrap();
        assert!(store.claude_generation(TERMINAL, 1).unwrap().is_none());
        assert!(
            store
                .newest_limit_stop("one", None, 1_500)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn codex_recovered_token_limit_uses_the_stop_time_on_a_new_generation() {
        use crate::{
            accounts::limits::Policy,
            wire::accounts::{AccountLimitWindow, LimitSource},
        };
        use serde_json::json;

        for (settled, lookup, reading) in [
            (6_000, 6_100, None),
            (6_000, 6_100, Some((100_u32, 2_000, 5_000))),
            (6_000, 6_100, Some((20, 5_500, 9_000))),
            (8 * 24 * 60 * 60 * 1_000, 8 * 24 * 60 * 60 * 1_000 + 1, None),
        ] {
            let mut stops = Stops::new(AccountClient::Codex);
            let paths = stops.fixture._platform.paths.clone();
            let home = paths.home().join(AccountClient::Codex.plain_home());
            stops.fixture.store.set_profile_paths(paths);
            stops.saves(1, (1_000, None), |state| {
                state.home = home.clone();
                state.binding.state = AdapterState::Running;
            });
            write_codex_stop_rollout(
                &home,
                &[
                    (1_010, json!({"type": "task_started", "turn_id": "cut"})),
                    (
                        1_120,
                        json!({"type": "token_count",
                    "rate_limits": {"rate_limit_reached_type": "primary"}}),
                    ),
                ],
            );
            let store = &mut stops.fixture.store;
            store
                .connection
                .execute(
                    "UPDATE generations SET state='ended', ended_at=?2, end_reason='core_crash'
                 WHERE terminal_id=?1 AND n=1",
                    params![Stops::AGENT, settled],
                )
                .unwrap();
            if let Some((used, sample, reset)) = reading {
                let mut account = store.account("one").unwrap().unwrap();
                let answer = Policy::default().reading(
                    LimitSource::CodexAppServer,
                    vec![AccountLimitWindow {
                        name: "codex.primary".into(),
                        model: None,
                        used_percent: Some(used.into()),
                        resets_at: Some(timestamp(reset)),
                        window_minutes: Some(300),
                        reached: used == 100,
                    }],
                    true,
                    sample,
                );
                store
                    .save_limit_answer(&mut account, answer, None, sample, sample)
                    .unwrap();
            }
            store.recover_claude().unwrap();
            let state = store.claude_generation(Stops::AGENT, 1).unwrap().unwrap();
            assert_eq!(state.ended_at_limit_since, Some(1_120));
            assert!(!state.began_turn());
            assert!(state.turn.end.is_none());
            let room_at = reading
                .filter(|(used, _, _)| *used < 100)
                .map(|(_, sample, _)| sample);
            let stop = store.newest_limit_stop("one", room_at, lookup).unwrap();
            assert_eq!(
                stop.map(|stop| (stop.is_of(Stops::AGENT), stop.since)),
                (reading.is_none() && lookup == 6_100).then_some((true, 1_120)),
                "a token-count-only stop must use its own date before evaluating reset, room or age"
            );
            assert!(
                store
                    .newest_limit_stop("two", None, lookup)
                    .unwrap()
                    .is_none()
            );
        }

        // A later generation that merely stood at an inherited stop cannot become its owner.
        let stops = Stops::new(AccountClient::Codex);
        stops.saves(1, (1_000, Some(1_300)), |state| stops_at(state, 1_120));
        stops.saves(2, (1_400, Some(2_000)), |state| {
            state.binding.state = AdapterState::AtLimit;
            state.binding.state_since = timestamp(1_120);
            state.carried_limit = Some(CarriedLimit {
                generation: 1,
                since: 1_120,
                resets_at: Some(5_000),
                by_person: false,
            });
        });
        let store = &stops.fixture.store;
        let resumed = store.claude_generation(Stops::AGENT, 2).unwrap().unwrap();
        let hold = store
            .limit_before_press(Stops::AGENT, 3, &resumed.binding.session, Some("one"))
            .unwrap()
            .unwrap();
        assert_eq!((hold.generation, hold.since), (1, 1_120));
    }

    /// The turn of this generation ran into the limit at this time.
    fn stops_at(state: &mut Generation, at: Millis) {
        use crate::agents::turn_end::{Named, TurnOutcome};

        state.last_prompt_submit = Some(at - 100);
        state
            .turn
            .ended_by_client(at, TurnOutcome::Failed, None, Named::default(), true);
        state.binding.state = AdapterState::AtLimit;
        state.binding.state_since = timestamp(at);
    }

    /// Only a turn that ended well takes the stop before it away, not one that runs, waits for an
    /// approval or was cut. An agent that never came to a limit has no stop.
    #[test]
    fn a_stop_stands_until_a_later_turn_of_its_agent_has_ended_well() {
        use crate::agents::turn_end::{Named, TurnOutcome};

        for client in CLIENTS {
            let stops = Stops::new(client);
            for state in [AdapterState::Running, AdapterState::WaitingApproval] {
                stops.saves(1, (1_000, None), |agent| {
                    agent.last_prompt_submit = Some(1_100);
                    agent.binding.state = state;
                });
                assert!(!stops.stands(9_000), "{client:?} {state:?} without a stop");
            }
            stops.saves(1, (1_000, Some(2_500)), |agent| stops_at(agent, 2_000));
            assert!(stops.stands(9_000), "{client:?} stopped");
            for (state, end, done, stands) in [
                (AdapterState::Running, None, None, true),
                (AdapterState::WaitingApproval, None, None, true),
                (
                    AdapterState::WaitingInput,
                    Some(TurnOutcome::Interrupted),
                    None,
                    true,
                ),
                (
                    AdapterState::WaitingInput,
                    Some(TurnOutcome::Failed),
                    None,
                    true,
                ),
                (
                    AdapterState::WaitingInput,
                    Some(TurnOutcome::Done),
                    None,
                    false,
                ),
                // The next turn after a good one brings nothing back.
                (AdapterState::Running, None, Some(3_100), false),
                (AdapterState::WaitingApproval, None, Some(3_100), false),
            ] {
                for ended in [None, Some(5_000)] {
                    stops.saves(2, (3_000, ended), |agent| {
                        agent.last_prompt_submit = Some(3_050);
                        if let Some(done) = done {
                            agent.turn.remember_done(done);
                        }
                        if let Some(end) = end {
                            let named = Named::default();
                            agent.turn.ended_by_client(3_200, end, None, named, false);
                        }
                        agent.binding.state = state;
                    });
                    assert_eq!(
                        stops.stands(9_000),
                        stands,
                        "{client:?} {state:?}, the turn ended {end:?}, a good one before {done:?}, \
                         the agent ended {ended:?}"
                    );
                }
            }
        }
    }

    /// The same in one generation: the agent goes on from its stop without a new start. A good turn
    /// from before the stop does not end it.
    #[test]
    fn a_stop_that_its_agent_has_left_stands_until_a_good_turn_after_it() {
        use crate::{
            agents::turn_end::{Named, TurnOutcome},
            wire::agents::{AdapterLimit, AdapterLimitKind, AdapterLimitSource},
        };

        for client in CLIENTS {
            let stops = Stops::new(client);
            for (state, end, stands) in [
                (AdapterState::Running, None, true),
                (AdapterState::WaitingApproval, None, true),
                (
                    AdapterState::WaitingInput,
                    Some(TurnOutcome::Interrupted),
                    true,
                ),
                (AdapterState::WaitingInput, Some(TurnOutcome::Done), false),
            ] {
                for ended in [None, Some(5_000)] {
                    stops.saves(1, (1_000, ended), |agent| {
                        agent.turn.remember_done(1_500);
                        stops_at(agent, 2_000);
                        agent.leaves_limit();
                        agent.turn.began();
                        agent.last_prompt_submit = Some(3_000);
                        if let Some(end) = end {
                            let named = Named::default();
                            agent.turn.ended_by_client(3_200, end, None, named, false);
                        }
                        agent.binding.state = state;
                    });
                    assert_eq!(
                        stops.stands(9_000),
                        stands,
                        "{client:?} left its stop, {state:?}, the turn ended {end:?}, the agent \
                         ended {ended:?}"
                    );
                }
            }

            // The reset that the stop named holds for it as before.
            stops.saves(1, (1_000, None), |agent| {
                stops_at(agent, 2_000);
                agent.binding.limit = Some(AdapterLimit {
                    kind: AdapterLimitKind::UsageLimit,
                    resets_at: Some(timestamp(8_000)),
                    source: AdapterLimitSource::Forwarder,
                });
                agent.leaves_limit();
                agent.binding.limit = None;
                agent.binding.state = AdapterState::Running;
            });
            assert!(stops.stands(7_000), "{client:?} before its reset");
            let stop = stops.fixture.store.newest_limit_stop("one", None, 7_000);
            let reset = stop.unwrap().unwrap().resets_at;
            assert_eq!(reset, Some(8_000), "{client:?} lost its named reset");
            assert!(!stops.stands(9_000), "{client:?} stands past its reset");
        }
    }

    /// The session goes on on another account and comes back. Its stop on the first one stands all
    /// the while, until a turn on that account has ended well.
    #[test]
    fn a_turn_on_another_account_leaves_a_stop_where_it_was() {
        for client in CLIENTS {
            let stops = Stops::new(client);
            stops.saves(1, (1_000, Some(2_500)), |agent| stops_at(agent, 2_000));
            let away = (Stops::AGENT, "two");
            stops.saves_in(away, 2, (3_000, Some(4_000)), |agent| {
                agent.last_prompt_submit = Some(3_050);
                agent.turn.remember_done(3_200);
            });
            assert!(stops.stands(9_000), "{client:?} works on another account");
            for (state, done, stands) in [
                (AdapterState::Running, None, true),
                (AdapterState::WaitingApproval, None, true),
                (AdapterState::Running, Some(5_200), false),
            ] {
                stops.saves(3, (5_000, None), |agent| {
                    agent.last_prompt_submit = Some(5_050);
                    if let Some(done) = done {
                        agent.turn.remember_done(done);
                    }
                    agent.binding.state = state;
                });
                assert_eq!(
                    stops.stands(9_000),
                    stands,
                    "{client:?} came back, {state:?}, a good turn since {done:?}"
                );
            }
        }
    }

    /// A start from history opens the session in a second tab. Each tab has its own stop, and a good
    /// turn of the session on the account ends both.
    #[test]
    fn a_session_in_a_second_tab_has_its_own_stop_and_ends_the_first_one() {
        const SECOND: &str = "0197f5a0-0000-7000-8000-000000000002";
        for client in CLIENTS {
            let stops = Stops::new(client);
            stops.saves(1, (1_000, Some(2_500)), |agent| {
                agent.last_prompt_submit = Some(1_050);
                agent.turn.remember_done(2_000);
            });
            assert!(!stops.stands(9_000), "{client:?} never stopped");
            stops.saves_in((SECOND, "one"), 1, (3_000, None), |agent| {
                stops_at(agent, 4_000);
            });
            assert!(stops.stands(9_000), "{client:?} stopped in the second tab");

            let stops = Stops::new(client);
            stops.saves(1, (1_000, Some(2_500)), |agent| stops_at(agent, 2_000));
            for (account, done, stands) in [
                ("one", None, true),
                ("two", Some(3_200), true),
                ("one", Some(3_200), false),
            ] {
                stops.saves_in((SECOND, account), 1, (3_000, None), |agent| {
                    agent.last_prompt_submit = Some(3_050);
                    if let Some(done) = done {
                        agent.turn.remember_done(done);
                    }
                    agent.binding.state = AdapterState::Running;
                });
                assert_eq!(
                    stops.stands(9_000),
                    stands,
                    "{client:?} goes on in a second tab on {account}, a good turn {done:?}"
                );
            }
        }
    }

    /// A stop without a named reset counts for the longest window of its client, from the stop. An
    /// agent that ended later, or that a person stopped and started again, makes it no younger.
    #[test]
    fn a_stop_without_a_reset_counts_for_the_longest_window_of_its_client() {
        use crate::wire::agents::{AdapterLimit, AdapterLimitKind, AdapterLimitSource};

        const MINUTE: Millis = 60_000;
        const DAY: Millis = 24 * 60 * MINUTE;
        let at = 100 * DAY;
        for client in CLIENTS {
            let days = match client {
                AccountClient::ClaudeCode | AccountClient::Codex | AccountClient::Antigravity => 7,
                AccountClient::QwenCode | AccountClient::OpenCode2 => 31,
            };
            for (age, stands) in [
                (days * DAY - MINUTE, true),
                (days * DAY, true),
                (days * DAY + MINUTE, false),
            ] {
                let stopped = at - age;
                let from = stopped - MINUTE;
                let live = Stops::new(client);
                live.saves(1, (from, None), |agent| stops_at(agent, stopped));
                assert_eq!(live.stands(at), stands, "{client:?} stands there for {age}");
                let late = Stops::new(client);
                late.saves(1, (from, Some(at - 3 * MINUTE)), |agent| {
                    stops_at(agent, stopped)
                });
                assert_eq!(late.stands(at), stands, "{client:?} ended late, {age}");
                late.saves(2, (at - 2 * MINUTE, Some(at - MINUTE)), |agent| {
                    agent.carried_limit = Some(CarriedLimit {
                        generation: 2,
                        since: at - 2 * MINUTE,
                        resets_at: None,
                        by_person: true,
                    });
                    agent.binding.state = AdapterState::AtLimit;
                    agent.binding.state_since = timestamp(at - 2 * MINUTE);
                });
                assert_eq!(late.stands(at), stands, "{client:?} came back late, {age}");
            }
        }
        // A named reset decides alone.
        for (age, reset, stands) in [(8 * DAY, at + DAY, true), (DAY, at - MINUTE, false)] {
            let dated = Stops::new(AccountClient::Codex);
            dated.saves(1, (at - age - MINUTE, None), |agent| {
                stops_at(agent, at - age);
                agent.binding.limit = Some(AdapterLimit {
                    kind: AdapterLimitKind::UsageLimit,
                    resets_at: Some(timestamp(reset)),
                    source: AdapterLimitSource::SessionFile,
                });
            });
            assert_eq!(dated.stands(at), stands, "{age} old, the reset at {reset}");
        }
    }

    struct Fixture {
        root: TempDir,
        _platform: Platform,
        _guard: InstanceGuard,
        store: Store,
    }

    fn fixture() -> Fixture {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        // Rows the real flow reaches through projects, worktrees and launches.
        store
            .connection
            .execute_batch(&format!(
                "PRAGMA foreign_keys = OFF;
                 INSERT INTO roles (id, project_id, key, title, client, state, created_at, updated_at)
                   VALUES ('{ROLE}', 'project-1', 'worker', 'Worker', 'claude_code', 'never_started', 0, 0);
                 INSERT INTO terminals (id, project_id, cwd, cwd_canonical, shell_program, shell_args, env_names,
                   cols, rows, state, generation, position, created_at, updated_at, role_id)
                   VALUES ('{TERMINAL}', 'project-1', '/', '/', 'sh', '[]', '[]', 80, 24, 'running', 1, 0, 0, 0, '{ROLE}');
                 INSERT INTO generations (terminal_id, n, state, boot, unit_kind, cwd_canonical,
                   core_instance, started_at, launch)
                   VALUES ('{TERMINAL}', 1, 'running', 'boot', 'session', '/', 'core', 0, '{{}}');"
            ))
            .unwrap();
        Fixture {
            root,
            _platform: platform,
            _guard: guard,
            store,
        }
    }

    /// Event: the successor of a hand-over never started, so its generation has no launch.
    #[test]
    fn a_chosen_client_stays_with_the_newest_launch() {
        let mut fixture = fixture();
        let codex = Some(AccountClient::Codex);
        assert_eq!(fixture.store.chosen_client(TERMINAL).unwrap(), None);
        let change = |client| crate::store::Change::SetChosenClient(TERMINAL, client);
        fixture.store.apply(&[change(codex)]).unwrap();
        fixture
            .store
            .connection
            .execute_batch(&format!(
                "INSERT INTO generations (terminal_id, n, state, boot, unit_kind, cwd_canonical,
                   core_instance, started_at)
                   VALUES ('{TERMINAL}', 2, 'running', 'boot', 'session', '/', 'core', 1);
                 UPDATE terminals SET generation = 2 WHERE id = '{TERMINAL}';"
            ))
            .unwrap();
        assert_eq!(fixture.store.chosen_client(TERMINAL).unwrap(), codex);
        fixture.store.apply(&[change(None)]).unwrap();
        assert_eq!(fixture.store.chosen_client(TERMINAL).unwrap(), None);
    }

    #[test]
    fn opencode_history_replay_counts_each_response_once_per_account() {
        use crate::wire::agents::AdapterTokens;

        let mut fixture = fixture();
        let launch = |account: &str| {
            serde_json::json!({
                "client": "open_code2",
                "account_id": account,
                "resolved_by": "explicit",
                "adapter_version": 1,
            })
            .to_string()
        };
        let records = ["msg_done", "msg_failed"].map(|id| UsageRecord {
            id: id.into(),
            model: "opencode/example".into(),
            hour: 0,
            at: 1000,
            tokens: AdapterTokens {
                input_tokens: 20,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                output_tokens: 19,
                reasoning_tokens: Some(7),
            },
        });
        fixture
            .store
            .connection
            .execute(
                "UPDATE generations SET launch = ?1 WHERE terminal_id = ?2 AND n = 1",
                params![launch("account-one"), TERMINAL],
            )
            .unwrap();
        for _ in 0..2 {
            fixture
                .store
                .write_opencode_usage(TERMINAL, 1, "ses_shared", &records)
                .unwrap();
        }
        let usage = fixture
            .store
            .generation_usage(TERMINAL, Some(1))
            .unwrap()
            .unwrap();
        assert_eq!(usage.output_tokens, 38);
        assert_eq!(usage.reasoning_tokens, Some(14));
        fixture
            .store
            .connection
            .execute(
                "INSERT INTO generations (terminal_id, n, state, boot, unit_kind, cwd_canonical,
                core_instance, started_at, launch) VALUES (?1, 2, 'running', 'boot', 'session',
                '/', 'core', 2000, ?2)",
                params![TERMINAL, launch("account-one")],
            )
            .unwrap();
        let late = UsageRecord {
            id: "msg_late".into(),
            model: records[0].model.clone(),
            hour: 0,
            at: 1001,
            tokens: records[0].tokens.clone(),
        };
        fixture
            .store
            .connection
            .execute(
                "UPDATE terminals SET generation = 2 WHERE id = ?1",
                [TERMINAL],
            )
            .unwrap();
        fixture
            .store
            .write_opencode_usage(TERMINAL, 1, "ses_shared", &[late])
            .unwrap();
        assert_eq!(
            fixture
                .store
                .generation_usage(TERMINAL, Some(1))
                .unwrap()
                .as_ref(),
            Some(&usage)
        );
        fixture
            .store
            .write_opencode_usage(TERMINAL, 2, "ses_shared", &records)
            .unwrap();
        assert!(
            fixture
                .store
                .generation_usage(TERMINAL, Some(2))
                .unwrap()
                .is_none()
        );
        fixture
            .store
            .connection
            .execute(
                "UPDATE generations SET launch = ?1 WHERE terminal_id = ?2 AND n = 2",
                params![launch("account-two"), TERMINAL],
            )
            .unwrap();
        fixture
            .store
            .write_opencode_usage(TERMINAL, 2, "ses_shared", &records)
            .unwrap();
        assert_eq!(
            fixture.store.generation_usage(TERMINAL, Some(2)).unwrap(),
            Some(usage)
        );
    }

    #[test]
    fn opencode_usage_locates_only_answers_on_the_model_named_by_the_launch() {
        use crate::{
            claude::{LaunchAccount, LaunchRequest},
            wire::{
                accounts::{AccountKind, ResolvedBy},
                agents::{AdapterTokens, UsageArgs},
            },
        };

        let mut fixture = fixture();
        let root = fixture.root.path().canonicalize().unwrap();
        let client = AccountClient::OpenCode2;
        let account = LaunchAccount {
            account_id: "account-one".into(),
            resolved_by: ResolvedBy::Explicit,
            kind: AccountKind::Subscription,
            program: root.join("opencode"),
            home: Some(root.join("account")),
            client_version: Some("2.5.1".into()),
        };
        let request = LaunchRequest {
            terminal_id: TERMINAL,
            role_id: ROLE,
            generation: 1,
            cwd: &root,
            owner_home: &root,
            account: &account,
            resume: None,
            model: Some("ollama/example"),
            effort: None,
            prompt: None,
            title: "Agent",
            forwarder: &root.join("ade-core"),
            generation_dir: &root.join("generation"),
        };
        let plan = client
            .definition()
            .adapter
            .launch(request, ade_platform::Environment::new(), 0)
            .unwrap();
        let answer = |id: &str, model: &str| UsageRecord {
            id: id.into(),
            model: model.into(),
            hour: 0,
            at: 1000,
            tokens: AdapterTokens {
                input_tokens: 12,
                cache_read_tokens: 2,
                cache_write_tokens: 0,
                output_tokens: 5,
                reasoning_tokens: Some(0),
            },
        };
        let read = |store: &Store| {
            store
                .usage(
                    &UsageArgs {
                        from: timestamp(0),
                        to: None,
                        after: None,
                        project_id: None,
                        role_id: None,
                    },
                    0,
                    None,
                    None,
                    100_000,
                )
                .unwrap()
                .buckets
        };
        let store = &mut fixture.store;
        store.put_claude_plan(TERMINAL, &plan).unwrap();
        store
            .write_opencode_usage(
                TERMINAL,
                1,
                "ses_unknown",
                &[answer("msg_unknown", "ollama/example")],
            )
            .unwrap();
        let unknown = read(store).pop().unwrap();
        assert_eq!(unknown.local_engine, None);
        assert_eq!(unknown.account_id.as_deref(), Some("account-one"));
        assert!(
            serde_json::to_value(unknown)
                .unwrap()
                .get("local_engine")
                .is_none()
        );

        // A new generation records a local model. The following response on a different
        // provider uses the same bare model id, but is not on the local endpoint.
        store
            .connection
            .execute_batch(&format!(
                "INSERT INTO generations (terminal_id, n, state, boot, unit_kind, cwd_canonical,
                   core_instance, started_at)
                   VALUES ('{TERMINAL}', 2, 'running', 'boot', 'session', '/', 'core', 1);
                 UPDATE terminals SET generation = 2 WHERE id = '{TERMINAL}';"
            ))
            .unwrap();
        let mut plan = plan;
        plan.generation.generation = 2;
        plan.record_local_model("Ollama Fork", "ollama/example")
            .unwrap();
        store.put_claude_plan(TERMINAL, &plan).unwrap();
        let answers = [
            answer("msg_local", "ollama/example"),
            answer("msg_changed", "vendor/example"),
        ];
        for _ in 0..2 {
            store
                .write_opencode_usage(TERMINAL, 2, "ses_mixed", &answers)
                .unwrap();
        }
        let buckets = read(store);
        assert_eq!(buckets.len(), 3);
        let local = &buckets[1];
        assert_eq!(local.model.as_deref(), Some("ollama/example"));
        assert_eq!(local.local_engine.as_deref(), Some("Ollama Fork"));
        assert_eq!(local.account_id, None);
        assert_eq!(local.cost_usd_estimate, None);
        assert_eq!(local.tokens, answers[0].tokens);
        let changed = &buckets[2];
        assert_eq!(changed.model.as_deref(), Some("vendor/example"));
        assert_eq!(changed.local_engine, None);
        assert_eq!(changed.account_id.as_deref(), Some("account-one"));
        assert_eq!(changed.tokens, answers[1].tokens);
    }

    #[test]
    fn an_opencode_local_launch_collects_usage_without_an_account() {
        let mut fixture = fixture();
        let store = &mut fixture.store;
        store
            .connection
            .execute(
                "UPDATE generations SET launch = ?1 WHERE terminal_id = ?2 AND n = 1",
                params![
                    serde_json::json!({
                        "client": AccountClient::OpenCode2,
                        "adapter_version": AccountClient::OpenCode2.definition().adapter.version(),
                        "local_model": {"engine": "llama-server", "model": "fixture/mini"},
                    })
                    .to_string(),
                    TERMINAL
                ],
            )
            .unwrap();
        let record = UsageRecord {
            id: "msg_local_only".into(),
            model: "fixture/mini".into(),
            hour: 0,
            at: 1000,
            tokens: crate::wire::agents::AdapterTokens {
                input_tokens: 8,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                output_tokens: 0,
                reasoning_tokens: None,
            },
        };
        store
            .write_opencode_usage(TERMINAL, 1, "ses_local", std::slice::from_ref(&record))
            .unwrap();
        assert_eq!(
            store.generation_usage(TERMINAL, Some(1)).unwrap(),
            Some(record.tokens)
        );
    }

    /// OpenCode keeps its sessions in the account's database, so a resume has no file to find.
    #[test]
    fn an_opencode_session_is_resumed_without_a_file_and_counted_once() {
        use crate::{
            claude::{LaunchAccount, LaunchRequest},
            wire::{
                accounts::{AccountKind, ResolvedBy},
                agents::{AdapterBoundBy, AdapterTokens},
            },
        };

        let mut fixture = fixture();
        let root = fixture.root.path().canonicalize().unwrap();
        let session = AdapterSession {
            client: AccountClient::OpenCode2,
            id: Some("ses_d5bff689fffeD80tR5rCZwq9ZS".into()),
            bound_by: Some(AdapterBoundBy::Launch),
            verification: AdapterVerification::Verified,
            resumable: true,
            bound_at: None,
        };
        let plan = |generation, resume| {
            let request = LaunchRequest {
                terminal_id: TERMINAL,
                role_id: ROLE,
                generation,
                cwd: &root,
                owner_home: &root,
                account: &LaunchAccount {
                    account_id: "account-one".into(),
                    resolved_by: ResolvedBy::Explicit,
                    kind: AccountKind::Subscription,
                    program: root.join("opencode"),
                    home: Some(root.join("account")),
                    client_version: Some("2.5.1".into()),
                },
                resume,
                model: None,
                effort: None,
                prompt: None,
                title: "Agent",
                forwarder: &root.join("ade-core"),
                generation_dir: &root.join("generation"),
            };
            let client = AccountClient::OpenCode2.definition();
            let env = ade_platform::Environment::new();
            client.adapter.launch(request, env, 0).unwrap()
        };
        let answer = |id: &str| UsageRecord {
            id: id.into(),
            model: "standin/preset".into(),
            hour: 0,
            at: 1000,
            tokens: AdapterTokens {
                input_tokens: 12,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                output_tokens: 5,
                reasoning_tokens: Some(0),
            },
        };
        let id = session.id.as_deref().unwrap();
        let store = &mut fixture.store;
        store.put_claude_plan(TERMINAL, &plan(1, None)).unwrap();
        store
            .write_opencode_usage(TERMINAL, 1, id, &[answer("msg_first")])
            .unwrap();
        store
            .connection
            .execute_batch(&format!(
                "INSERT INTO generations (terminal_id, n, state, boot, unit_kind, cwd_canonical,
                   core_instance, started_at, launch)
                   VALUES ('{TERMINAL}', 2, 'running', 'boot', 'session', '/', 'core', 2000, '{{}}');
                 UPDATE terminals SET generation = 2 WHERE id = '{TERMINAL}';"
            ))
            .unwrap();

        let resumed = store.put_claude_plan(TERMINAL, &plan(2, Some(&session)));
        assert!(resumed.is_ok(), "the resume is refused: {resumed:?}");
        let state = store.claude_generation(TERMINAL, 2).unwrap().unwrap();
        assert_eq!(state.binding.session_mode, AdapterSessionMode::Resume);
        assert_eq!(state.binding.session.id.as_deref(), Some(id));
        // The server lists the whole session, the answers of the generation before included.
        store
            .write_opencode_usage(
                TERMINAL,
                2,
                id,
                &[answer("msg_first"), answer("msg_second")],
            )
            .unwrap();
        for generation in [1, 2] {
            let usage = store.generation_usage(TERMINAL, Some(generation)).unwrap();
            assert_eq!(usage, Some(answer("").tokens), "generation {generation}");
        }
    }

    /// Event: the end of a launch of OpenCode is proved only when the tab's next one runs, which
    /// reads the rules that both share.
    #[test]
    fn the_rules_of_a_tab_go_with_its_last_launch() {
        let fixture = fixture();
        let terminal = uuid::Uuid::now_v7().to_string();
        let tab = fixture.root.path().join("agents").join(&terminal);
        let rules = ["opencode-introduction.md", "opencode-language.md"].map(|name| tab.join(name));
        for generation in ["1", "2"] {
            std::fs::create_dir_all(tab.join(generation)).unwrap();
            std::fs::write(tab.join(generation).join("opencode-settings.json"), "{}").unwrap();
        }
        for rule in &rules {
            std::fs::write(rule, "A rule").unwrap();
        }
        let clean = |generation| {
            let store = &fixture.store;
            store.clean_claude_directory(fixture.root.path(), &terminal, generation);
        };
        clean(1);
        assert!(!tab.join("1").exists());
        assert!(rules.iter().all(|rule| rule.exists()));
        clean(2);
        assert!(!tab.exists());
    }

    fn generation() -> Generation {
        let binding = AdapterBinding {
            role_id: ROLE.into(),
            client: AccountClient::ClaudeCode,
            session_mode: AdapterSessionMode::New,
            model: None,
            effort: None,
            session: AdapterSession {
                client: AccountClient::ClaudeCode,
                id: Some(SESSION.into()),
                bound_by: None,
                verification: AdapterVerification::Pending,
                resumable: false,
                bound_at: None,
            },
            state: AdapterState::Starting,
            state_since: timestamp(1_000),
            idle_confirmed_at: None,
            limit: None,
            last_error: None,
            usage: None,
            notes: Vec::new(),
            gate_stop: None,
            profile: None,
        };
        Generation::new_unbound(binding, 1, PathBuf::from("/home"))
    }

    impl Store {
        /// Rows changed by every statement so far.
        fn changes(&self) -> u64 {
            self.connection.total_changes()
        }
    }

    fn cursor(store: &Store, path: &Path) -> i64 {
        store
            .connection
            .query_row(
                "SELECT read_bytes FROM adapter_cursors WHERE terminal_id = ?1 AND path = ?2",
                params![TERMINAL, path.to_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn count(store: &Store, table: &str) -> i64 {
        store
            .connection
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap()
    }

    /// Adapter review B1: a session id leases only for the client that wrote it.
    #[test]
    fn a_lease_is_held_for_its_own_client_only() {
        let fixture = fixture();
        let launch = |client: &str| {
            fixture
                .store
                .connection
                .execute(
                    "UPDATE generations SET launch = json_object('client', ?1, 'session_id', ?2)",
                    params![client, SESSION],
                )
                .unwrap();
        };
        let holder = |client| {
            fixture
                .store
                .claude_lease(SESSION, "another-role", client)
                .unwrap()
        };

        launch("qwen_code");
        assert_eq!(holder(AccountClient::QwenCode).unwrap().role, ROLE);
        assert!(
            holder(AccountClient::ClaudeCode).is_none(),
            "a Qwen generation held a Claude session of the same text"
        );

        launch("claude_code");
        assert_eq!(holder(AccountClient::ClaudeCode).unwrap().role, ROLE);
        assert!(holder(AccountClient::QwenCode).is_none());
    }

    /// ADE-597: a tab that no longer runs its client holds no conversation back for good.
    #[test]
    fn a_plain_terminal_has_its_session_only_while_it_may_run() {
        const TAB: &str = "terminal-plain";
        let fixture = fixture();
        let database = &fixture.store.connection;
        database
            .execute_batch(&format!(
                "INSERT INTO terminals (id, project_id, cwd, cwd_canonical, shell_program, shell_args,
                   env_names, cols, rows, state, generation, position, created_at, updated_at)
                   VALUES ('{TAB}', 'project-1', '/', '/', '/opt/bin/claude', '[]', '[]', 80, 24,
                     'running', 1, 1, 0, 0);
                 INSERT INTO generations (terminal_id, n, state, boot, unit_kind, cwd_canonical,
                   core_instance, started_at)
                   VALUES ('{TAB}', 1, 'ended', 'boot', 'session', '/', 'core', 0);"
            ))
            .unwrap();
        let start = |program: &str, args: &[&str]| {
            database
                .execute(
                    "UPDATE terminals SET shell_program = ?1, shell_args = ?2 WHERE id = ?3",
                    params![program, serde_json::to_string(args).unwrap(), TAB],
                )
                .unwrap();
        };
        let has = |client, own: &str| {
            let found = fixture.store.session_terminal(client, SESSION, own);
            found.unwrap().map(|row| row.id)
        };

        let tab = Some(TAB.to_owned());
        for (client, program, args) in [
            (AccountClient::ClaudeCode, "claude", ["--resume", SESSION]),
            (AccountClient::QwenCode, "qwen", ["--resume", SESSION]),
            (AccountClient::Codex, "codex", ["resume", SESSION]),
        ] {
            start(&format!("/opt/bin/{program}"), &args);
            assert_eq!(has(client, ""), tab, "{program}");
            assert_eq!(has(client, TAB), None, "{program}: its own tab");
        }
        // The same text in another client's terminal, another session, and no session at all.
        assert_eq!(has(AccountClient::ClaudeCode, ""), None);
        start("/opt/bin/claude", &["--resume", "another"]);
        assert_eq!(has(AccountClient::ClaudeCode, ""), None);
        start("/opt/bin/claude", &["--resume"]);
        assert_eq!(has(AccountClient::ClaudeCode, ""), None);

        start("/opt/bin/claude", &["--resume", SESSION]);
        for (state, survivors, held) in [
            ("starting", "none", true),
            ("running", "none", true),
            ("exited", "possible", false),
            ("lost", "possible", true),
            ("lost", "none", false),
            ("closed", "possible", false),
        ] {
            database
                .execute(
                    "UPDATE terminals SET state = ?1 WHERE id = ?2",
                    [state, TAB],
                )
                .unwrap();
            database
                .execute(
                    "UPDATE generations SET survivors = ?1 WHERE terminal_id = ?2",
                    [survivors, TAB],
                )
                .unwrap();
            let found = has(AccountClient::ClaudeCode, "").is_some();
            assert_eq!(found, held, "{state}, survivors {survivors}");
        }
    }

    /// A stop, a failed start and another session in between do not hide what the session ran on.
    #[test]
    fn a_session_is_remembered_with_the_model_its_last_running_launch_had() {
        let fixture = fixture();
        let launched = |n: i64, session: &str, model: Option<&str>, ran: bool| {
            let mut state = generation();
            state.binding.client = AccountClient::OpenCode2;
            state.binding.session.client = AccountClient::OpenCode2;
            state.binding.session.id = Some(session.into());
            state.session_model = Model::picked(model, None).unwrap();
            fixture
                .store
                .connection
                .execute(
                    "INSERT OR REPLACE INTO generations (terminal_id, n, state, boot, process,
                       unit_kind, cwd_canonical, core_instance, started_at, launch)
                     VALUES (?1, ?2, 'ended', 'boot', ?3, 'session', '/', 'core', ?2, ?4)",
                    params![
                        TERMINAL,
                        n,
                        ran.then_some("{}"),
                        serde_json::json!({"client": "open_code2", "adapter": state}).to_string()
                    ],
                )
                .unwrap();
        };
        let last = |session: &str| {
            let model = fixture.store.last_session_model(session).unwrap();
            model.map(|model| model.name)
        };
        launched(1, "ses_one", Some("standin/preset"), true);
        assert_eq!(last("ses_one").as_deref(), Some("standin/preset"));
        launched(2, "ses_one", Some("standin/changed"), true);
        launched(3, "ses_two", Some("standin/other"), true);
        launched(4, "ses_one", Some("standin/preset"), false);
        launched(5, "ses_one", None, true);
        assert_eq!(last("ses_one").as_deref(), Some("standin/changed"));
        assert_eq!(last("ses_none"), None);
    }

    #[test]
    fn a_known_cursor_is_not_written_again() {
        let fixture = fixture();
        let path = fixture.root.path().join("session.jsonl");
        let connection = &fixture.store.connection;
        let before = fixture.store.changes();
        add_cursor(connection, TERMINAL, 1, &path, 0).unwrap();
        assert_eq!(fixture.store.changes() - before, 1);
        add_cursor(connection, TERMINAL, 1, &path, 0).unwrap();
        add_cursor(connection, TERMINAL, 1, &path, 5).unwrap();
        assert_eq!(fixture.store.changes() - before, 1);
        assert_eq!(cursor(&fixture.store, &path), 0);
    }

    #[test]
    fn a_saved_codex_default_generation_stops_following_a_replaced_home() {
        use crate::{
            agents::codex_binding,
            pty::{SyntheticPaths, synthetic_account},
            store::Change,
            wire::accounts::HomeLocation,
        };

        let mut fixture = fixture();
        let client = AccountClient::Codex;
        let home = fixture._platform.paths.home().join(client.plain_home());
        let day = home.join("sessions/2026/12/11");
        fs::create_dir_all(&day).unwrap();
        let paths = std::sync::Arc::new(SyntheticPaths {
            paths: fixture._platform.paths.clone(),
            profile: home.clone(),
        });
        let mut account = synthetic_account(paths.as_ref(), "codex-default", &home, client, 0);
        account.account.home.location = HomeLocation::ClientDefault;
        fixture.store.set_profile_paths(paths);
        fixture
            .store
            .apply(&[Change::PutAccount(&account)])
            .unwrap();

        let mut state = generation();
        state.home = home.clone();
        state.binding.client = client;
        state.binding.session.client = client;
        state.binding.session.verification = AdapterVerification::Verified;
        fixture.store.connection.execute(
            "UPDATE generations SET launch = json_object('account_id', ?1, 'client', 'codex', 'adapter', json(?2))",
            params![account.account.id, serde_json::to_string(&state).unwrap()],
        ).unwrap();
        let mut state = fixture
            .store
            .claude_generation(TERMINAL, 1)
            .unwrap()
            .unwrap();
        assert!(matches!(&state.profile, ProfileScope::Bound(..)));
        assert!(state.profile.current());

        let rollout = day.join(format!("rollout-2026-12-11T00-00-00-{SESSION}.jsonl"));
        let meta = serde_json::json!({"type": "session_meta", "payload": {"id": SESSION}});
        let started = serde_json::json!({
            "timestamp": "2026-12-11T00:00:01.000Z",
            "type": "event_msg", "payload": {"type": "task_started"},
        });
        fs::write(&rollout, format!("{meta}\n{started}\n")).unwrap();
        codex_binding::follow_rollout(&mut state, 2_000);
        assert_eq!(state.binding.state, AdapterState::Running);
        let mut watch = crate::dialogue::Watch::default();
        assert_eq!(
            watch.grown(&state, 2_000),
            Some(fs::metadata(&rollout).unwrap().len())
        );

        fs::rename(&home, fixture.root.path().join("parked-codex-home")).unwrap();
        fs::create_dir_all(&day).unwrap();
        fs::write(home.join("directory-v2"), b"").unwrap();
        let completed = serde_json::json!({
            "timestamp": "2026-12-11T00:00:02.000Z",
            "type": "event_msg", "payload": {"type": "task_complete"},
        });
        fs::write(&rollout, format!("{meta}\n{started}\n{completed}\n")).unwrap();
        codex_binding::follow_rollout(&mut state, 3_000);
        assert_eq!(state.binding.state, AdapterState::Running);
        assert_eq!(watch.grown(&state, 3_000), Some(0));
        assert_eq!(watch.grown(&state, 4_000), None);
    }

    /// The core stopped after Codex wrote the end of its turn and before the next look at it.
    #[test]
    fn a_codex_refusal_is_read_when_the_core_starts_again() {
        use crate::agents::turn_end::{OwnWork, TurnOutcome};

        let mut fixture = fixture();
        let home = fixture.root.path().join("codex");
        let sessions = home.join("sessions");
        fs::create_dir_all(&sessions).unwrap();
        let mut state = generation();
        state.home = home;
        state.binding.client = AccountClient::Codex;
        state.binding.state = AdapterState::Running;
        let session = &mut state.binding.session;
        session.client = AccountClient::Codex;
        session.verification = AdapterVerification::Verified;
        session.bound_at = Some(Some(timestamp(1_000)));
        fixture
            .store
            .connection
            .execute(
                "UPDATE generations SET state = 'ended', ended_at = 3000, end_reason = 'core_crash',
                   launch = json_object('client', 'codex', 'adapter', json(?1))",
                [serde_json::to_string(&state).unwrap()],
            )
            .unwrap();
        let meta = serde_json::json!({"type": "session_meta", "payload": {"id": SESSION}});
        let end = serde_json::json!({
            "timestamp": timestamp(2_000), "type": "event_msg",
            "payload": {"type": "task_complete", "error": {"codex_error_info": "cyber_policy"}},
        });
        let rollout = sessions.join(format!("rollout-1970-01-01T00-00-01-{SESSION}.jsonl"));
        fs::write(rollout, format!("{meta}\n{end}\n")).unwrap();

        // The second start finds the generation ended and changes nothing.
        for _ in 0..2 {
            fixture.store.recover_claude().unwrap();
            let state = fixture.store.claude_generation(TERMINAL, 1);
            let state = state.unwrap().unwrap();
            assert_eq!(state.binding.state, AdapterState::Ended);
            let end = state.turn.end.as_ref().unwrap();
            assert_eq!(end.outcome, TurnOutcome::Refused);
            assert_eq!(end.code.as_deref(), Some("cyber_policy"));
            assert_eq!(end.at, 2_000);
            assert_eq!(state.turn.own_work(), OwnWork::Unknown);
        }
    }

    #[test]
    fn a_saved_generation_cannot_count_replacement_transcript_bytes() {
        use crate::{
            pty::{SyntheticPaths, synthetic_account},
            store::Change,
        };

        let mut fixture = fixture();
        let home = fixture.root.path().join("selected-profile");
        let project = home.join("projects").join("project");
        fs::create_dir_all(&project).unwrap();
        let paths = std::sync::Arc::new(SyntheticPaths {
            paths: fixture._platform.paths.clone(),
            profile: home.clone(),
        });
        fixture.store.set_profile_paths(paths.clone());
        let mut old = synthetic_account(paths.as_ref(), "old", &home, AccountClient::ClaudeCode, 0);
        fixture.store.apply(&[Change::PutAccount(&old)]).unwrap();

        let mut state = generation();
        state.home = home.clone();
        state.binding.session.verification = AdapterVerification::Verified;
        let path = project.join(format!("{SESSION}.jsonl"));
        state.confirmation = Some(Confirmation::Confirmed(
            crate::claude::SessionStartEvidence {
                generation: state.generation,
                source: crate::claude::StartSource::Startup,
                session_id: SESSION.into(),
                transcript_path: Some(path.clone()),
            },
        ));
        fixture.store.connection.execute(
            "UPDATE generations SET launch = json_object('account_id', 'old', 'client', 'claude_code', 'adapter', json(?1))",
            [serde_json::to_string(&state).unwrap()],
        ).unwrap();
        let mut state = fixture
            .store
            .claude_generation(TERMINAL, 1)
            .unwrap()
            .unwrap();
        let dialogue = crate::wire::agents::DialogueReadArgs {
            terminal_id: TERMINAL.into(),
            before: None,
            after: None,
            limit: None,
        };
        let usage_line = |id: &str| {
            format!(
                "{}\n",
                serde_json::json!({
                    "type":"assistant", "timestamp":"2026-12-11T01:00:00Z",
                    "message":{"id":id,"model":"synthetic","usage":{"input_tokens":3,"output_tokens":4}}
                })
            )
        };
        fs::write(&path, usage_line("original")).unwrap();
        fixture
            .store
            .sync_claude_usage(TERMINAL, &mut state, false)
            .unwrap();
        assert_eq!(count(&fixture.store, "usage_records"), 1);
        assert!(
            crate::dialogue::read(&state, &dialogue)
                .unwrap_or_else(|_| panic!("expected a dialogue response for the intact profile"))
                .size
                .is_some()
        );
        let original_end = state.usage_ends[&path];
        let original_cursor = cursor(&fixture.store, &path);
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"{\"type\":\"user\",\"message\":{}}\n")
            .unwrap();
        fixture
            .store
            .sync_claude_usage(TERMINAL, &mut state, false)
            .unwrap();
        assert!(!fixture.store.pending_cursors.is_empty());
        fs::rename(&home, fixture.root.path().join("parked-profile")).unwrap();
        fs::create_dir_all(&project).unwrap();
        fs::write(home.join("directory-v2"), b"").unwrap();
        fs::write(&path, usage_line("replacement").repeat(4)).unwrap();
        assert!(
            state.transcript().is_err(),
            "a detached reader also revalidates"
        );
        assert_eq!(
            crate::dialogue::read(&state, &dialogue)
                .unwrap_or_else(|_| panic!("expected a dialogue response for the replaced profile"))
                .reason,
            Some(crate::wire::agents::DialogueUnavailable::FileUnreadable)
        );
        assert!(
            fixture
                .store
                .save_claude_with_cursors(TERMINAL, &state, true)
                .is_err()
        );
        fixture
            .store
            .sync_claude_usage(TERMINAL, &mut state, true)
            .unwrap();
        assert!(state.binding.notes.contains(&AdapterNote::UsageUnreadable));
        assert!(!state.binding.session.resumable);
        assert_eq!(
            state.usage_ends[&path],
            original_end + b"{\"type\":\"user\",\"message\":{}}\n".len() as u64
        );
        assert_eq!(cursor(&fixture.store, &path), original_cursor);
        assert!(fixture.store.pending_cursors.is_empty());
        assert_eq!(count(&fixture.store, "usage_records"), 1);
        let counted_account: String = fixture
            .store
            .connection
            .query_row("SELECT account_id FROM usage_buckets", [], |row| row.get(0))
            .unwrap();
        assert_eq!(counted_account, "old");

        old.profile_retired = true;
        let fresh = synthetic_account(paths.as_ref(), "fresh", &home, AccountClient::ClaudeCode, 2);
        fixture
            .store
            .apply(&[Change::PutAccount(&old), Change::PutAccount(&fresh)])
            .unwrap();
        fixture
            .store
            .connection
            .execute("UPDATE generations SET ended_at = 5", [])
            .unwrap();
        fixture.store.recover_claude().unwrap();
        let retired = fixture
            .store
            .claude_generation(TERMINAL, 1)
            .unwrap()
            .unwrap();
        assert!(retired.transcript().is_err());
        assert_eq!(retired.binding.session.id.as_deref(), Some(SESSION));
        assert_eq!(cursor(&fixture.store, &path), original_cursor);
        assert_eq!(count(&fixture.store, "usage_records"), 1);
    }

    #[test]
    fn claude_cursor_uses_exact_reader_path_text() {
        let mut fixture = fixture();
        let home = fixture.root.path().join("selected-profile");
        let name = format!("{SESSION}.jsonl");
        let reported_path = home.join("projects/project").join(&name);
        let component_project = home.join("projects").join("project");
        let component_path = component_project.join(&name);
        fs::create_dir_all(&component_project).expect("create synthetic transcript directory");
        let line = format!(
            "{}\n",
            serde_json::json!({
                "type": "assistant", "timestamp": "2026-12-11T01:00:00Z",
                "message": {
                    "id": "original", "model": "synthetic",
                    "usage": {"input_tokens": 3, "output_tokens": 4}
                }
            })
        );
        fs::write(&reported_path, &line).expect("write synthetic transcript");

        let mut state = generation();
        state.home = home;
        state.binding.session.verification = AdapterVerification::Verified;
        state.confirmation = Some(Confirmation::Confirmed(
            crate::claude::SessionStartEvidence {
                generation: state.generation,
                source: crate::claude::StartSource::Startup,
                session_id: SESSION.into(),
                transcript_path: Some(reported_path.clone()),
            },
        ));
        let transcript = state
            .transcript()
            .expect("validate reported transcript")
            .expect("find reported transcript");
        assert_eq!(transcript.session_id, SESSION);
        assert!(transcript.path == reported_path, "reported path differs");
        assert!(transcript.path == component_path, "component path differs");

        let reader_text = transcript.path.to_str().unwrap();
        let reported_text = reported_path.to_str().unwrap();
        let component_text = component_path.to_str().unwrap();
        assert!(
            reader_text == component_text,
            "reader text differs from component text"
        );
        let reported_text_matches = reported_text == reader_text;
        assert_eq!(
            reported_text_matches,
            std::path::MAIN_SEPARATOR == '/',
            "unexpected spelling relationship in the synthetic fixture"
        );

        fixture
            .store
            .sync_claude_usage(TERMINAL, &mut state, false)
            .expect("sync synthetic transcript");
        assert_eq!(count(&fixture.store, "usage_records"), 1);
        assert_eq!(
            state.usage_ends.get(&reported_path).copied(),
            Some(line.len() as u64)
        );
        assert_eq!(count(&fixture.store, "adapter_cursors"), 1);

        let connection = &fixture.store.connection;
        let generation = sqlite_integer(state.generation).unwrap();
        let stored_text: String = connection
            .query_row(
                "SELECT path FROM adapter_cursors WHERE terminal_id = ?1 AND generation = ?2",
                params![TERMINAL, generation],
                |row| row.get(0),
            )
            .expect("read stored cursor key");
        assert!(
            stored_text == reader_text,
            "stored cursor text differs from reader text"
        );

        let exact_cursor = |path_text: &str| -> Option<i64> {
            connection
                .query_row(
                    "SELECT read_bytes FROM adapter_cursors
                     WHERE terminal_id = ?1 AND generation = ?2 AND path = ?3",
                    params![TERMINAL, generation, path_text],
                    |row| row.get(0),
                )
                .optional()
                .expect("look up exact cursor key")
        };
        let expected_cursor = Some(line.len() as i64);
        assert_eq!(exact_cursor(reader_text), expected_cursor);
        assert_eq!(exact_cursor(component_text), expected_cursor);
        assert_eq!(
            exact_cursor(reported_text),
            expected_cursor.filter(|_| reported_text_matches)
        );
    }

    #[test]
    fn independent_runtime_history_is_read_with_its_own_healthy_registration() {
        use crate::{pty::synthetic_account, store::Change};

        let mut fixture = fixture();
        let paths = fixture._platform.paths.clone();
        fixture.store.set_profile_paths(paths.clone());
        let home = fixture.root.path().join("qwen-profile");
        let other = fixture.root.path().join("other-qwen-profile");
        let shared = fixture.root.path().join("shared-runtime");
        let project = shared.join("projects/project/chats");
        fs::create_dir(&home).unwrap();
        fs::create_dir(&other).unwrap();
        fs::create_dir_all(&project).unwrap();
        let row = synthetic_account(paths.as_ref(), "qwen", &home, AccountClient::QwenCode, 0);
        let other = synthetic_account(
            paths.as_ref(),
            "other-qwen",
            &other,
            AccountClient::QwenCode,
            0,
        );
        fixture
            .store
            .apply(&[Change::PutAccount(&row), Change::PutAccount(&other)])
            .unwrap();

        let path = project.join(format!("{SESSION}.jsonl"));
        fs::write(&path, b"{}\n").unwrap();
        let mut state = generation();
        state.home = shared;
        state.binding.client = AccountClient::QwenCode;
        state.binding.session.client = AccountClient::QwenCode;
        state.binding.session.verification = AdapterVerification::Verified;
        state.confirmation = Some(Confirmation::Confirmed(
            crate::claude::SessionStartEvidence {
                generation: state.generation,
                source: crate::claude::StartSource::Startup,
                session_id: SESSION.into(),
                transcript_path: Some(path.clone()),
            },
        ));
        fixture.store.connection.execute(
            "UPDATE generations SET launch = json_object('account_id', 'qwen', 'client', 'qwen_code', 'adapter', json(?1))",
            [serde_json::to_string(&state).unwrap()],
        ).unwrap();
        let state = fixture
            .store
            .claude_generation(TERMINAL, 1)
            .unwrap()
            .unwrap();
        assert_eq!(state.transcript().unwrap().unwrap().path, path);
        fs::rename(&home, fixture.root.path().join("parked-qwen")).unwrap();
        assert!(state.transcript().is_err());
        let mut independent = state.clone();
        independent.generation = 2;
        fixture.store.connection.execute(
            "INSERT INTO generations (terminal_id, n, state, boot, unit_kind, cwd_canonical, core_instance, started_at, launch)
             VALUES (?1, 2, 'running', 'boot', 'session', '/', 'core', 1,
               json_object('account_id', 'other-qwen', 'client', 'qwen_code', 'adapter', json(?2)))",
            params![TERMINAL, serde_json::to_string(&independent).unwrap()],
        ).unwrap();
        let independent = fixture
            .store
            .claude_generation(TERMINAL, 2)
            .unwrap()
            .unwrap();
        assert_eq!(independent.transcript().unwrap().unwrap().path, path);
    }

    #[test]
    fn the_overloads_of_the_last_half_hour_come_from_subscriptions_only() {
        const MINUTE: i64 = 60_000;
        const NOW: i64 = 100 * MINUTE;
        let fixture = fixture();
        let db = &fixture.store.connection;
        for (id, client, kind) in [
            ("claude", "claude_code", "subscription"),
            ("codex", "codex", "subscription"),
            ("key", "claude_code", "api_key"),
        ] {
            db.execute(
                "INSERT INTO accounts (id, client, label, kind, home_path, home_canonical,
                 home_file_id, home_location, home_origin, projection, sign_in, created_at, updated_at)
                 VALUES (?1, ?2, ?1, ?3, ?1, ?1, ?1, 'ade', 'created', 'none', '{}', 1, 1)",
                params![id, client, kind],
            )
            .unwrap();
        }
        let noted = |n: i64, account: &str, ended: Option<i64>, overloads: serde_json::Value| {
            db.execute(
                "INSERT INTO generations (terminal_id, n, state, boot, unit_kind, cwd_canonical,
                 core_instance, started_at, ended_at, launch)
                 VALUES (?1, ?2, CASE WHEN ?4 IS NULL THEN 'running' ELSE 'ended' END, 'boot',
                 'session', '/', 'core', 0, ?4,
                 json_object('account_id', ?3, 'adapter', json_object('overloads', json(?5))))",
                params![TERMINAL, n, account, ended, overloads.to_string()],
            )
            .unwrap();
        };
        let entry = |model: &str, at: i64| serde_json::json!({"model": model, "at": at});
        let old = NOW - 30 * MINUTE;
        let running = [
            entry("now", NOW),
            entry("last", old + 1),
            entry("over", old),
            entry("ahead", NOW + 1),
        ];
        noted(2, "claude", None, serde_json::json!(running));
        let mut high = entry("sol", NOW - MINUTE);
        high["effort"] = serde_json::json!("high");
        noted(3, "codex", Some(NOW), serde_json::json!([high]));
        noted(4, "key", None, serde_json::json!([entry("metered", NOW)]));

        let mut found: Vec<_> = (fixture.store.overloaded_models(NOW).unwrap().into_iter())
            .map(|block| (block.model, block.client, block.effort, block.at))
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        let (claude, high) = (AccountClient::ClaudeCode, Some(crate::pick::Effort::High));
        assert_eq!(
            found,
            [
                ("last".to_owned(), claude, None, old + 1),
                ("now".to_owned(), claude, None, NOW),
                ("sol".to_owned(), AccountClient::Codex, high, NOW - MINUTE),
            ]
        );
    }

    #[test]
    fn an_adapter_state_that_is_stored_writes_nothing() {
        let mut fixture = fixture();
        let mut state = generation();
        let before = fixture.store.changes();
        // The first save writes the generation and the role row it drives.
        fixture.store.save_claude(TERMINAL, &state).unwrap();
        assert_eq!(fixture.store.changes() - before, 2);
        let saved = fixture.store.changes();
        fixture.store.save_claude(TERMINAL, &state).unwrap();
        assert_eq!(fixture.store.changes(), saved, "an identical state wrote");

        // A change the role row does not carry writes the generation only.
        state.usage_ends.insert(PathBuf::from("/a.jsonl"), 10);
        fixture.store.save_claude(TERMINAL, &state).unwrap();
        assert_eq!(fixture.store.changes() - saved, 1);
        let saved = fixture.store.changes();
        fixture.store.save_claude(TERMINAL, &state).unwrap();
        assert_eq!(fixture.store.changes(), saved);

        // A change the role row carries writes both once.
        state.binding.state = AdapterState::Running;
        state.binding.state_since = timestamp(2_000);
        fixture.store.save_claude(TERMINAL, &state).unwrap();
        assert_eq!(fixture.store.changes() - saved, 2);
        let saved = fixture.store.changes();
        fixture.store.save_claude(TERMINAL, &state).unwrap();
        assert_eq!(fixture.store.changes(), saved);
        let (stored, since): (String, i64) = fixture
            .store
            .connection
            .query_row("SELECT state, state_since FROM roles", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!((stored.as_str(), since), ("running", 2_000));
    }

    #[test]
    fn a_cursor_over_bytes_without_usage_waits_for_data_or_a_final_drain() {
        let mut fixture = fixture();
        let state = generation();
        let path = fixture.root.path().join(format!("{SESSION}.jsonl"));
        let chatter = b"{\"type\":\"user\",\"message\":{}}\n";
        std::fs::write(&path, chatter).unwrap();
        add_cursor(&fixture.store.connection, TERMINAL, 1, &path, 0).unwrap();
        let transcript = Transcript {
            path: path.clone(),
            session_id: SESSION.into(),
        };
        let length = |path: &Path| std::fs::metadata(path).unwrap().len();

        // Bytes with no usage move the cursor in memory only.
        let before = fixture.store.changes();
        let end = length(&path);
        fixture
            .store
            .drain_claude(TERMINAL, &state, &transcript, false, end)
            .unwrap();
        assert_eq!(fixture.store.changes(), before);
        assert_eq!(cursor(&fixture.store, &path), 0);
        // Reading again finds nothing new and writes nothing.
        fixture
            .store
            .drain_claude(TERMINAL, &state, &transcript, false, end)
            .unwrap();
        assert_eq!(fixture.store.changes(), before);

        // A usage record stores itself, its bucket and the cursor in one commit.
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        writeln!(
            file,
            "{}",
            serde_json::json!({"type":"assistant","timestamp":"2026-12-11T01:00:00Z","message":{
                "id":"msg-1","model":"m","usage":{"input_tokens":3,"output_tokens":4}}})
        )
        .unwrap();
        let end = length(&path);
        let before = fixture.store.changes();
        fixture
            .store
            .drain_claude(TERMINAL, &state, &transcript, false, end)
            .unwrap();
        assert_eq!(
            fixture.store.changes() - before,
            3,
            "record, bucket, cursor"
        );
        assert_eq!(cursor(&fixture.store, &path), end as i64);
        assert_eq!(count(&fixture.store, "usage_records"), 1);
        // A restart that rereads from the stored cursor counts nothing twice.
        fixture.store.pending_cursors.clear();
        let before = fixture.store.changes();
        fixture
            .store
            .drain_claude(TERMINAL, &state, &transcript, true, end)
            .unwrap();
        assert_eq!(fixture.store.changes(), before);

        // The final drain stores a cursor that waited.
        writeln!(file, "{{\"type\":\"user\",\"message\":{{}}}}").unwrap();
        let end = length(&path);
        let before = fixture.store.changes();
        fixture
            .store
            .drain_claude(TERMINAL, &state, &transcript, false, end)
            .unwrap();
        assert_eq!(fixture.store.changes(), before);
        fixture
            .store
            .drain_claude(TERMINAL, &state, &transcript, true, end)
            .unwrap();
        assert_eq!(fixture.store.changes() - before, 1);
        assert_eq!(cursor(&fixture.store, &path), end as i64);
        assert!(fixture.store.pending_cursors.is_empty());
        assert_eq!(count(&fixture.store, "usage_records"), 1);
    }

    fn key(path: &Path) -> CursorKey {
        (TERMINAL.into(), 1, path.to_str().unwrap().into())
    }

    /// A transcript with one line that holds no usage, and a cursor row at 0.
    fn transcript_with_chatter(fixture: &Fixture) -> (PathBuf, Transcript) {
        let path = fixture.root.path().join(format!("{SESSION}.jsonl"));
        std::fs::write(&path, b"{\"type\":\"user\",\"message\":{}}\n").unwrap();
        add_cursor(&fixture.store.connection, TERMINAL, 1, &path, 0).unwrap();
        let transcript = Transcript {
            path: path.clone(),
            session_id: SESSION.into(),
        };
        (path, transcript)
    }

    #[test]
    fn a_pending_cursor_rides_with_the_next_observed_length_save() {
        let mut fixture = fixture();
        let mut state = generation();
        fixture.store.save_claude(TERMINAL, &state).unwrap();
        let (path, transcript) = transcript_with_chatter(&fixture);
        let end = std::fs::metadata(&path).unwrap().len();
        fixture
            .store
            .drain_claude(TERMINAL, &state, &transcript, false, end)
            .unwrap();
        assert_eq!(cursor(&fixture.store, &path), 0);

        // A save that does not ask for cursors leaves it pending.
        state.usage_ends.insert(path.clone(), end);
        let before = fixture.store.changes();
        fixture.store.save_claude(TERMINAL, &state).unwrap();
        assert_eq!(fixture.store.changes() - before, 1, "generation only");
        assert_eq!(cursor(&fixture.store, &path), 0);

        // The save of the next growth carries it: the generation row and the
        // cursor row, in one transaction.
        state.usage_ends.insert(path.clone(), end + 10);
        let before = fixture.store.changes();
        fixture
            .store
            .save_claude_with_cursors(TERMINAL, &state, true)
            .unwrap();
        assert_eq!(fixture.store.changes() - before, 2);
        assert_eq!(cursor(&fixture.store, &path), end as i64);
        assert!(fixture.store.pending_cursors.is_empty());
    }

    #[test]
    fn a_pending_cursor_is_stored_alone_on_a_tick_without_growth() {
        let mut fixture = fixture();
        let state = generation();
        let (path, transcript) = transcript_with_chatter(&fixture);
        let end = std::fs::metadata(&path).unwrap().len();
        fixture
            .store
            .drain_claude(TERMINAL, &state, &transcript, false, end)
            .unwrap();
        let before = fixture.store.changes();
        fixture.store.flush_pending(TERMINAL, 1).unwrap();
        assert_eq!(fixture.store.changes() - before, 1);
        assert_eq!(cursor(&fixture.store, &path), end as i64);
        // The next quiet tick has nothing to store.
        let before = fixture.store.changes();
        fixture.store.flush_pending(TERMINAL, 1).unwrap();
        assert_eq!(fixture.store.changes(), before);
        // Another generation's pending cursor is left alone.
        fixture
            .store
            .pending_cursors
            .insert((TERMINAL.into(), 2, "/other".into()), (5, Instant::now()));
        fixture.store.flush_pending(TERMINAL, 1).unwrap();
        assert_eq!(fixture.store.pending_cursors.len(), 1);
    }

    #[test]
    fn the_backstop_stores_a_pending_cursor_after_thirty_seconds() {
        let mut fixture = fixture();
        let state = generation();
        let (path, transcript) = transcript_with_chatter(&fixture);
        let end = std::fs::metadata(&path).unwrap().len();
        fixture
            .store
            .drain_claude(TERMINAL, &state, &transcript, false, end)
            .unwrap();
        let (_, since) = fixture.store.pending_cursors[&key(&path)];
        let before = fixture.store.changes();
        fixture
            .store
            .flush_cursor(&key(&path), false, since + Duration::from_secs(29))
            .unwrap();
        assert_eq!(fixture.store.changes(), before, "stored too early");
        assert_eq!(cursor(&fixture.store, &path), 0);
        fixture
            .store
            .flush_cursor(&key(&path), false, since + Duration::from_secs(31))
            .unwrap();
        assert_eq!(fixture.store.changes() - before, 1);
        assert_eq!(cursor(&fixture.store, &path), end as i64);
        assert!(fixture.store.pending_cursors.is_empty());
    }

    #[test]
    fn task_usage_follows_record_time_through_return_reassignment_and_replay() {
        let mut fixture = fixture();
        let state = generation();
        let at: i64 = 1_797_001_200_000; // All records share an hour in the usage ledger.
        fixture.store.connection.execute(
            "INSERT INTO task_assignments (id, task_id, role_id, purpose, attempt, by_actor, started_at, ended_at)
             VALUES ('a','first',?1,'work',1,'{}',?2,?3),
                    ('b','second',?1,'review',1,'{}',?4,NULL)",
            params![ROLE, at + 10, at + 20, at + 30],
        ).unwrap();
        let path = fixture.root.path().join(format!("{SESSION}.jsonl"));
        let transcript = Transcript {
            path: path.clone(),
            session_id: SESSION.into(),
        };
        let record = |id: &str, delta: i64, tokens: u64| {
            serde_json::json!({
                "type": "assistant", "timestamp": timestamp(at + delta),
                "message": {"id": id, "model": "model", "usage": {"input_tokens": tokens, "output_tokens": 0}}
            })
        };
        let mut file = std::fs::File::create(&path).unwrap();
        for (id, delta, tokens) in [
            ("before", 9, 1),
            ("start", 10, 2),
            ("after-return", 25, 4),
            ("next", 30, 8),
        ] {
            writeln!(file, "{}", record(id, delta, tokens)).unwrap();
        }
        add_cursor(&fixture.store.connection, TERMINAL, 1, &path, 0).unwrap();
        let totals = |store: &Store| {
            let task = |id: &str| {
                store
                    .connection
                    .query_row(
                        "SELECT input_tokens FROM task_usage WHERE assignment_id = ?1",
                        [id],
                        |row| row.get::<_, i64>(0),
                    )
                    .unwrap()
            };
            let ledger: i64 = store
                .connection
                .query_row("SELECT sum(input_tokens) FROM usage_buckets", [], |row| {
                    row.get(0)
                })
                .unwrap();
            (task("a"), task("b"), ledger)
        };
        let end = std::fs::metadata(&path).unwrap().len();
        fixture
            .store
            .drain_claude(TERMINAL, &state, &transcript, true, end)
            .unwrap();
        assert_eq!(totals(&fixture.store), (6, 8, 15));
        fixture
            .store
            .connection
            .execute("UPDATE adapter_cursors SET read_bytes = 0", [])
            .unwrap();
        fixture
            .store
            .drain_claude(TERMINAL, &state, &transcript, true, end)
            .unwrap();
        assert_eq!(totals(&fixture.store), (6, 8, 15));

        for (seat, standing, id) in [
            ("pm", None, "pm"),
            ("lead", None, "lead"),
            ("worker", Some("{}"), "standing"),
        ] {
            fixture
                .store
                .connection
                .execute(
                    "UPDATE roles SET seat = ?1, standing = ?2 WHERE id = ?3",
                    params![seat, standing, ROLE],
                )
                .unwrap();
            writeln!(file, "{}", record(id, 40, 1)).unwrap();
            let end = file.metadata().unwrap().len();
            fixture
                .store
                .drain_claude(TERMINAL, &state, &transcript, true, end)
                .unwrap();
        }
        assert_eq!(totals(&fixture.store), (6, 8, 18));
    }

    #[test]
    fn a_pending_span_lost_in_a_crash_is_replayed_without_counting_twice() {
        let mut fixture = fixture();
        let state = generation();
        let path = fixture.root.path().join(format!("{SESSION}.jsonl"));
        let record = serde_json::json!({"type":"assistant","timestamp":"2026-12-11T01:00:00Z",
            "message":{"id":"msg-1","model":"m","usage":{"input_tokens":3,"output_tokens":4}}});
        std::fs::write(
            &path,
            format!("{record}\n{{\"type\":\"user\",\"message\":{{}}}}\n"),
        )
        .unwrap();
        add_cursor(&fixture.store.connection, TERMINAL, 1, &path, 0).unwrap();
        let transcript = Transcript {
            path: path.clone(),
            session_id: SESSION.into(),
        };
        let end = std::fs::metadata(&path).unwrap().len();
        let tokens = |store: &Store| -> i64 {
            store
                .connection
                .query_row("SELECT sum(input_tokens) FROM usage_buckets", [], |row| {
                    row.get(0)
                })
                .unwrap()
        };
        fixture
            .store
            .drain_claude(TERMINAL, &state, &transcript, true, end)
            .unwrap();
        assert_eq!(
            (tokens(&fixture.store), cursor(&fixture.store, &path)),
            (3, end as i64)
        );

        // The cursor write is lost with the process: the stored cursor is back
        // at the start and nothing is pending.
        fixture
            .store
            .connection
            .execute("UPDATE adapter_cursors SET read_bytes = 0", [])
            .unwrap();
        fixture.store.pending_cursors.clear();
        fixture
            .store
            .drain_claude(TERMINAL, &state, &transcript, true, end)
            .unwrap();
        assert_eq!(
            (
                tokens(&fixture.store),
                count(&fixture.store, "usage_records")
            ),
            (3, 1),
            "the replayed record counted again"
        );
        assert_eq!(cursor(&fixture.store, &path), end as i64);
    }

    /// ADE-91 review B1: every Antigravity conversation's file is named `transcript.jsonl`, so the
    /// ledger's session is the conversation folder's name, not the file stem.
    #[test]
    fn two_antigravity_conversations_with_a_response_at_step_one_are_both_stored() {
        let mut fixture = fixture();
        let mut state = generation();
        state.binding.client = AccountClient::Antigravity;
        let ids = [
            "00000000-0000-4000-8000-000000000001",
            "00000000-0000-4000-8000-000000000007",
        ];
        for (id, output) in ids.iter().zip([5, 12]) {
            let path = fixture
                .root
                .path()
                .join("brain")
                .join(id)
                .join(".system_generated/logs/transcript.jsonl");
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let step = serde_json::json!({"step_index": 1, "type": "PLANNER_RESPONSE",
                "created_at": "2026-12-11T03:01:28Z", "model": "m",
                "input_tokens": 100, "cache_read_tokens": 0, "output_tokens": output});
            std::fs::write(&path, format!("{step}\n")).unwrap();
            add_cursor(&fixture.store.connection, TERMINAL, 1, &path, 0).unwrap();
            let end = std::fs::metadata(&path).unwrap().len();
            state.usage_ends.insert(path, end);
        }
        fixture
            .store
            .drain_observed_usage(TERMINAL, &state, true)
            .unwrap();
        assert_eq!(count(&fixture.store, "usage_records"), 2);
        let sessions: Vec<String> = fixture
            .store
            .connection
            .prepare("SELECT session_id FROM usage_records ORDER BY session_id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(sessions, ids);
        let output: i64 = fixture
            .store
            .connection
            .query_row("SELECT sum(output_tokens) FROM usage_buckets", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(output, 17);
    }

    #[test]
    fn a_process_tree_is_stored_only_when_it_changes() {
        let mut fixture = fixture();
        let identity = |pid| ProcessIdentity {
            pid,
            started: "1".into(),
            boot: "boot".into(),
        };
        let tree = |members: Vec<ProcessIdentity>| RecordedTree {
            tag: "terminal-1:1".into(),
            containment: Containment::Session { sid: 3, tty: None },
            root: identity(3),
            members,
        };
        let process = serde_json::to_string(&identity(3)).unwrap();
        fixture
            .store
            .connection
            .execute("UPDATE generations SET process = ?1", [process])
            .unwrap();

        let before = fixture.store.changes();
        assert!(
            fixture
                .store
                .record_tree(TERMINAL, 1, tree(vec![]))
                .unwrap()
        );
        assert_eq!(fixture.store.changes() - before, 1);
        let saved = fixture.store.changes();
        assert!(
            !fixture
                .store
                .record_tree(TERMINAL, 1, tree(vec![]))
                .unwrap()
        );
        assert_eq!(fixture.store.changes(), saved);
        assert!(
            fixture
                .store
                .record_tree(TERMINAL, 1, tree(vec![identity(4)]))
                .unwrap()
        );
        assert_eq!(fixture.store.changes() - saved, 1);
    }
}
