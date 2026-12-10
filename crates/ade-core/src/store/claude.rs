//! Durable Claude Code session state and transcript cursors in the S2 store.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use super::{
    Store, StoreError,
    entities::{sqlite_integer, unsigned},
};
use crate::{
    claude::{Confirmation, Generation, LaunchPlan, Transcript},
    supervisor::now,
    wire::agents::{AdapterNote, AdapterSession, AdapterSessionMode, AdapterVerification},
};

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

    /// Called after generation admission, before spawn. This also fences the old reader on resume.
    pub fn put_claude_plan(&mut self, terminal: &str, plan: &LaunchPlan) -> Result<(), StoreError> {
        let state = &plan.generation;
        let mut recorded = plan.recorded.clone();
        recorded["adapter"] = serde_json::to_value(state)?;
        let boundary = if state.binding.session_mode == AdapterSessionMode::Resume {
            let id = state
                .binding
                .session
                .id
                .as_deref()
                .ok_or(StoreError::InvalidData("missing Claude resume id"))?;
            let transcript = Transcript::find(&state.home, id)?
                .ok_or(StoreError::InvalidData("missing Claude resume transcript"))?;
            self.drain_previous_claude(terminal, state.generation, &transcript.path)?;
            let length = transcript.path.metadata()?.len();
            Some((transcript, length))
        } else {
            None
        };
        let tx = self.connection.transaction()?;
        let updated = tx.execute(
            "UPDATE generations SET launch = ?3 WHERE terminal_id = ?1 AND n = ?2",
            params![
                terminal,
                sqlite_integer(state.generation)?,
                recorded.to_string()
            ],
        )?;
        if updated != 1 {
            return Err(StoreError::InvalidData(
                "Claude generation has not been admitted",
            ));
        }
        if let Some((transcript, length)) = boundary {
            add_cursor(&tx, terminal, state.generation, &transcript.path, length)?;
        }
        save_role(&tx, terminal, state)?;
        tx.commit()?;
        Ok(())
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
        let transcript = match state.transcript() {
            Ok(transcript) => transcript,
            Err(_) => {
                set_unreadable(state, true);
                return Ok(());
            }
        };
        state.binding.session.resumable = transcript.is_some();
        let Some(transcript) = transcript else {
            return Ok(());
        };
        add_cursor(
            &self.connection,
            terminal,
            state.generation,
            &transcript.path,
            0,
        )?;
        let unreadable = self.drain_claude(terminal, state, &transcript, drain)?;
        set_unreadable(state, unreadable);
        Ok(())
    }

    fn drain_previous_claude(
        &mut self,
        terminal: &str,
        next: u64,
        path: &Path,
    ) -> Result<(), StoreError> {
        let old = self.connection.query_row(
            "SELECT MAX(generation) FROM adapter_cursors WHERE terminal_id = ?1 AND generation < ?2 AND path = ?3",
            params![terminal, sqlite_integer(next)?, path_text(path)?],
            |row| row.get::<_, Option<i64>>(0),
        )?;
        if let Some(old) = old {
            self.retry_claude_cursor(terminal, unsigned(old)?, path)?;
        }
        Ok(())
    }

    fn retry_claude_cursor(
        &mut self,
        terminal: &str,
        generation: u64,
        path: &Path,
    ) -> Result<(), StoreError> {
        if let Some(mut state) = self.claude_generation(terminal, generation)?
            && matches!(&state.confirmation, Some(Confirmation::Confirmed(_)))
            && let Some(id) = path.file_stem().and_then(|id| id.to_str())
        {
            let transcript = Transcript {
                path: path.into(),
                session_id: id.into(),
            };
            let unreadable = self.drain_claude(terminal, &state, &transcript, true)?;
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
                "SELECT terminal_id, n, ended_at FROM generations WHERE ended_at IS NOT NULL AND json_type(launch, '$.adapter') = 'object'",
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
            let paths = {
                let mut query = self.connection.prepare(
                    "SELECT path FROM adapter_cursors WHERE terminal_id = ?1 AND generation = ?2",
                )?;
                query
                    .query_map(params![terminal, sqlite_integer(generation)?], |row| {
                        row.get::<_, String>(0)
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            for path in paths {
                self.retry_claude_cursor(&terminal, generation, Path::new(&path))?;
            }
            if let Some(mut state) = self.claude_generation(&terminal, generation)?
                && state.binding.state != crate::wire::agents::AdapterState::Ended
            {
                self.sync_claude_usage(&terminal, &mut state, true)?;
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
        let end = match boundary
            .map(unsigned)
            .transpose()?
            .or_else(|| transcript.path.metadata().ok().map(|meta| meta.len()))
        {
            Some(end) => end,
            None => return Ok(true),
        };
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

fn set_unreadable(state: &mut Generation, unreadable: bool) {
    state
        .binding
        .notes
        .retain(|note| *note != AdapterNote::UsageUnreadable);
    if unreadable {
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
    if let Some(previous) = previous {
        let previous: AdapterSession = serde_json::from_str(&previous)?;
        if previous.id.is_some() && previous.id != binding.session.id {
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
