//! Durable Claude Code session state and transcript cursors in the S2 store.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use rusqlite::{Connection, OptionalExtension, params};

use super::{
    Store, StoreError,
    entities::{sqlite_integer, unsigned},
};
use crate::{
    claude::{Confirmation, Generation, LaunchPlan, Transcript},
    supervisor::now,
    wire::{
        accounts::AccountBinding,
        agents::{AdapterNote, AdapterSession, AdapterSessionMode, AdapterVerification},
    },
};

#[derive(Debug)]
pub struct PreparedLaunch {
    terminal: String,
    state: Generation,
    recorded: serde_json::Value,
    boundaries: Vec<(PathBuf, u64)>,
}

pub(crate) struct SessionLease {
    pub(crate) role: String,
    pub(crate) terminal: String,
    pub(crate) generation: u64,
    pub(crate) active: bool,
}

impl PreparedLaunch {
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
        save_role(connection, &self.terminal, &self.state)
    }
}

impl Store {
    pub fn claude_generation(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<Option<Generation>, StoreError> {
        let data = self.connection.query_row(
            "SELECT json_extract(launch, '$.adapter') FROM generations WHERE terminal_id = ?1 AND n = ?2",
            params![terminal, sqlite_integer(generation)?],
            |row| row.get::<_, Option<String>>(0),
        ).optional()?.flatten();
        data.map(|text| serde_json::from_str(&text).map_err(StoreError::from))
            .transpose()
    }

    /// Attach a plan to an existing generation.
    pub fn put_claude_plan(&mut self, terminal: &str, plan: &LaunchPlan) -> Result<(), StoreError> {
        let launch = self.prepare_claude_launch(terminal, plan)?;
        self.apply(&[super::Change::PutClaudeLaunch(&launch)])
    }

    /// Drain the old reader and capture the boundary before reserving the new generation.
    pub(crate) fn prepare_claude_launch(
        &mut self,
        terminal: &str,
        plan: &LaunchPlan,
    ) -> Result<PreparedLaunch, StoreError> {
        let mut state = plan.generation.clone();
        if state.previous.is_none() {
            state.previous = self.role_session(terminal)?;
        }
        let boundaries = if state.binding.session_mode == AdapterSessionMode::Resume {
            let id = state
                .binding
                .session
                .id
                .as_deref()
                .ok_or(StoreError::InvalidData("missing Claude resume id"))?;
            let transcript = Transcript::find(&state.home, id)?
                .ok_or(StoreError::InvalidData("missing Claude resume transcript"))?;
            let mut paths = transcript.subagents()?;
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
                self.retry_claude_usage(terminal, generation)?;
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
        let mut recorded = plan.recorded.clone();
        recorded["adapter"] = serde_json::to_value(&state)?;
        Ok(PreparedLaunch {
            terminal: terminal.into(),
            state,
            recorded,
            boundaries,
        })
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

    /// The spawn expectation and any subsequently verified session belong to the generation until exit is proved.
    pub(crate) fn claude_lease(
        &self,
        id: &str,
        role: &str,
    ) -> Result<Option<SessionLease>, StoreError> {
        let holder = self.connection.query_row(
            "SELECT t.role_id, t.id, g.n, g.ended_at IS NULL
             FROM generations g JOIN terminals t ON t.id = g.terminal_id
             WHERE json_extract(g.launch, '$.client') = 'claude_code'
               AND (g.ended_at IS NULL OR g.survivors = 'possible')
               AND (json_extract(g.launch, '$.session_id') = ?1
                    OR EXISTS (SELECT 1 FROM json_each(g.launch, '$.adapter.leased_sessions') WHERE value = ?1))
             ORDER BY t.role_id = ?2, g.n LIMIT 1",
            params![id, role],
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

    pub(crate) fn save_claude(
        &mut self,
        terminal: &str,
        state: &Generation,
    ) -> Result<(), StoreError> {
        let tx = self.connection.transaction()?;
        tx.execute(
            "UPDATE generations SET launch = json_set(launch, '$.adapter', json(?3)) WHERE terminal_id = ?1 AND n = ?2",
            params![terminal, sqlite_integer(state.generation)?, serde_json::to_string(state)?],
        )?;
        save_role(&tx, terminal, state)?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn has_unreadable_prior_claude_usage(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(
               SELECT 1 FROM generations g, json_each(g.launch, '$.adapter.binding.notes') note
               WHERE g.terminal_id = ?1 AND g.n < ?2 AND note.value = 'usage_unreadable'
             )",
            params![terminal, sqlite_integer(generation)?],
            |row| row.get(0),
        )?)
    }

    pub fn sync_claude_usage(
        &mut self,
        terminal: &str,
        state: &mut Generation,
        drain: bool,
    ) -> Result<(), StoreError> {
        if state.binding.session.verification != AdapterVerification::Verified {
            return Ok(());
        }
        let cursors = self.claude_cursor_paths(terminal, state.generation)?;
        let id = state.binding.session.id.as_deref().unwrap_or_default();
        let cached = cursors.iter().find(|path| {
            path.file_stem().is_some_and(|stem| stem == id)
                && Transcript::session_path(path).as_ref() == Some(path)
        });
        let transcript = match cached {
            Some(path) => Ok(Some(Transcript {
                path: path.clone(),
                session_id: id.into(),
            })),
            None => state.transcript(),
        };
        let (discovered, mut unreadable) = match transcript {
            Ok(Some(main)) => {
                state.binding.session.resumable = main.path.is_file();
                let (mut paths, failed) = match main.subagents() {
                    Ok(paths) => (paths, false),
                    Err(_) => (Vec::new(), true),
                };
                paths.push(main);
                (paths, failed)
            }
            Ok(None) => {
                state.binding.session.resumable = false;
                (Vec::new(), false)
            }
            Err(_) => {
                state.binding.session.resumable = false;
                (Vec::new(), true)
            }
        };
        let before = state.usage_ends.clone();
        for transcript in discovered {
            if let Ok(metadata) = fs::metadata(&transcript.path) {
                add_cursor(
                    &self.connection,
                    terminal,
                    state.generation,
                    &transcript.path,
                    0,
                )?;
                state.usage_ends.insert(transcript.path, metadata.len());
            }
        }
        if state.usage_ends != before {
            // A retry may only use a byte range observed while the generation owned the session.
            self.save_claude(terminal, state)?;
        }
        unreadable |= self.drain_observed_usage(terminal, state, drain)?;
        set_unreadable(state, unreadable);
        Ok(())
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
               AND json_type(g.launch, '$.adapter.confirmation.Confirmed') = 'object'",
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
        drain: bool,
    ) -> Result<bool, StoreError> {
        let mut unreadable = false;
        for (path, end) in &state.usage_ends {
            let Some(session_path) = Transcript::session_path(path) else {
                continue;
            };
            let Some(id) = session_path.file_stem().and_then(|id| id.to_str()) else {
                continue;
            };
            let transcript = Transcript {
                path: path.clone(),
                session_id: id.into(),
            };
            unreadable |= self.drain_claude(terminal, state, &transcript, drain, *end)?;
        }
        Ok(unreadable)
    }

    fn retry_claude_usage(&mut self, terminal: &str, generation: u64) -> Result<(), StoreError> {
        let Some(mut state) = self.claude_generation(terminal, generation)? else {
            return Ok(());
        };
        if !state.usage_ends.is_empty()
            && matches!(&state.confirmation, Some(Confirmation::Confirmed(_)))
        {
            let unreadable = self.drain_observed_usage(terminal, &state, true)?;
            let before = state.binding.notes.clone();
            set_unreadable(&mut state, unreadable);
            if state.binding.notes != before {
                self.save_claude(terminal, &state)?;
            }
        }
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
                   ))",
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
            self.retry_claude_usage(&terminal, generation)?;
            if let Some(mut state) = self.claude_generation(&terminal, generation)?
                && state.binding.state != crate::wire::agents::AdapterState::Ended
            {
                state.usage_incomplete = has_unobserved_usage(&state);
                let unreadable = state.binding.notes.contains(&AdapterNote::UsageUnreadable);
                set_unreadable(&mut state, unreadable);
                state.end(at);
                self.save_claude(&terminal, &state)?;
            }
        }
        Ok(())
    }

    /// Each committed batch advances only past complete, readable records.
    fn drain_claude(
        &mut self,
        terminal: &str,
        state: &Generation,
        transcript: &Transcript,
        drain: bool,
        observed_end: u64,
    ) -> Result<bool, StoreError> {
        let path = path_text(&transcript.path)?;
        let generation = state.generation;
        let (cursor, boundary) = self.connection.query_row(
            "SELECT c.read_bytes, (SELECT MIN(boundary) FROM adapter_cursors
             WHERE terminal_id = c.terminal_id AND path = c.path AND generation > c.generation)
             FROM adapter_cursors c WHERE c.terminal_id = ?1 AND c.generation = ?2 AND c.path = ?3",
            params![terminal, sqlite_integer(generation)?, path],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?)),
        )?;
        let mut cursor = unsigned(cursor)?;
        let end = boundary
            .map(unsigned)
            .transpose()?
            .map_or(observed_end, |b| b.min(observed_end));
        while cursor < end {
            let at = now();
            let batch =
                match transcript.batch(cursor, Some(end), state.binding.model.as_deref(), at) {
                    Ok(batch) => batch,
                    Err(_) => return Ok(true),
                };
            if batch.read_bytes != cursor {
                let tx = self.connection.transaction()?;
                for record in batch.records {
                    let client = "claude_code";
                    let inserted = tx.execute(
                        "INSERT INTO usage_records (client, session_id, record_id, counted_at)
                         VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO NOTHING",
                        params![client, transcript.session_id, record.id, at],
                    )?;
                    if inserted != 0 {
                        let tokens = record.tokens;
                        tx.execute(
                            "INSERT INTO usage_buckets (terminal_id, generation, session_id, model, hour, project_id,
                              role_id, client, account_id, input_tokens, cache_read_tokens, cache_write_tokens, output_tokens, source)
                             SELECT ?1, ?2, ?3, ?4, ?5, t.project_id, t.role_id, ?6,
                              json_extract(g.launch, '$.account_id'), ?7, ?8, ?9, ?10, 'transcript'
                             FROM terminals t JOIN generations g ON g.terminal_id = t.id AND g.n = ?2 WHERE t.id = ?1
                             ON CONFLICT DO UPDATE SET input_tokens = input_tokens + excluded.input_tokens,
                              cache_read_tokens = cache_read_tokens + excluded.cache_read_tokens,
                              cache_write_tokens = cache_write_tokens + excluded.cache_write_tokens,
                              output_tokens = output_tokens + excluded.output_tokens",
                            params![terminal, sqlite_integer(generation)?, transcript.session_id, record.model, record.hour, client,
                                sqlite_integer(tokens.input_tokens)?, sqlite_integer(tokens.cache_read_tokens)?, sqlite_integer(tokens.cache_write_tokens)?, sqlite_integer(tokens.output_tokens)?],
                        )?;
                    }
                }
                tx.execute("UPDATE adapter_cursors SET read_bytes = ?4 WHERE terminal_id = ?1 AND generation = ?2 AND path = ?3",
                    params![terminal, sqlite_integer(generation)?, path, sqlite_integer(batch.read_bytes)?])?;
                tx.commit()?;
                cursor = batch.read_bytes;
            }
            if batch.unreadable || !drain || !batch.more {
                return Ok(batch.unreadable || (drain && cursor < end));
            }
        }
        Ok(cursor > end)
    }

    pub(crate) fn clean_claude_directory(&self, root: &Path, terminal: &str, generation: u64) {
        if uuid::Uuid::parse_str(terminal).is_err() {
            return;
        }
        let parent = root.join("agents").join(terminal);
        let dir = parent.join(generation.to_string());
        let _ = std::fs::remove_file(dir.join("claude-settings.json"));
        let _ = std::fs::remove_dir(dir);
        let _ = std::fs::remove_dir(parent);
    }
}

fn has_unobserved_usage(state: &Generation) -> bool {
    let grew = |path: &Path| {
        let end = state.usage_ends.get(path).copied().unwrap_or_default();
        fs::metadata(path).is_ok_and(|metadata| metadata.is_file() && metadata.len() > end)
    };
    state.usage_ends.keys().any(|path| grew(path))
        || state.transcript().ok().flatten().is_some_and(|main| {
            grew(&main.path)
                || main
                    .subagents()
                    .is_ok_and(|paths| paths.iter().any(|transcript| grew(&transcript.path)))
        })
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

fn add_cursor(
    connection: &Connection,
    terminal: &str,
    generation: u64,
    path: &Path,
    boundary: u64,
) -> Result<(), StoreError> {
    connection.execute(
        "INSERT INTO adapter_cursors (terminal_id, generation, path, boundary, read_bytes)
         VALUES (?1, ?2, ?3, ?4, ?4) ON CONFLICT DO NOTHING",
        params![
            terminal,
            sqlite_integer(generation)?,
            path_text(path)?,
            sqlite_integer(boundary)?
        ],
    )?;
    Ok(())
}

fn save_role(
    connection: &Connection,
    terminal: &str,
    state: &Generation,
) -> Result<(), StoreError> {
    let binding = &state.binding;
    let prior = connection.query_row(
        "SELECT r.session, r.history FROM roles r JOIN terminals t ON t.role_id = r.id WHERE t.id = ?1 AND t.generation = ?2",
        params![terminal, sqlite_integer(state.generation)?],
        |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, String>(1)?)),
    ).optional()?;
    let Some((previous, history)) = prior else {
        return Ok(());
    };
    let mut history: Vec<AdapterSession> = serde_json::from_str(&history)?;
    history.retain(|session| session.id != binding.session.id);
    if let Some(previous) = previous {
        let previous: AdapterSession = serde_json::from_str(&previous)?;
        if previous.id.is_some()
            && previous.id != binding.session.id
            && previous.verification != AdapterVerification::Pending
        {
            history.insert(0, previous);
            history.truncate(20);
        }
    }
    let state_name = serde_json::to_value(binding.state)?;
    connection.execute(
        "UPDATE roles SET session = ?2, state = ?3, updated_at = ?4, history = ?5, state_since = ?6
         WHERE id = ?1 AND removed_at IS NULL",
        params![
            binding.role_id,
            serde_json::to_string(&binding.session)?,
            state_name.as_str(),
            now(),
            serde_json::to_string(&history)?,
            chrono::DateTime::parse_from_rfc3339(&binding.state_since)
                .ok()
                .map(|at| at.timestamp_millis())
        ],
    )?;
    Ok(())
}
