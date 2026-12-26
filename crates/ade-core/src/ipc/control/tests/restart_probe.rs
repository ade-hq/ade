//! Diagnostics for the ADE-892 restart probe branch.
use std::time::Instant;

use rusqlite::OpenFlags;

use super::*;
use crate::wire::accounts::parse_limit_timestamp;

pub(super) struct Probe(Mutex<Phase>);

struct Phase {
    name: &'static str,
    began: Instant,
    trace_from: usize,
    marks: Vec<(String, u128)>,
    launches: Vec<(u128, Uuid)>,
}

impl Probe {
    pub(super) fn launch(&self, session: &str) {
        if let Ok(session) = Uuid::parse_str(session) {
            let mut phase = self.0.lock().unwrap();
            let elapsed = phase.began.elapsed().as_millis();
            phase.launches.push((elapsed, session));
        }
    }
}

pub(super) fn install(core: &mut Core) {
    // Episodes have no updated_at. Record writes here, including updates that add no history row.
    core.db()
        .execute_batch(
            "CREATE TABLE probe_episode_writes (id TEXT PRIMARY KEY, at INTEGER NOT NULL);
             CREATE TRIGGER probe_episode_insert AFTER INSERT ON recovery_episodes BEGIN
               INSERT OR REPLACE INTO probe_episode_writes VALUES
                 (new.id, CAST(unixepoch('subsec') * 1000 AS INTEGER));
             END;
             CREATE TRIGGER probe_episode_update AFTER UPDATE ON recovery_episodes BEGIN
               UPDATE probe_episode_writes
                 SET at = CAST(unixepoch('subsec') * 1000 AS INTEGER)
                 WHERE id = new.id;
             END;",
        )
        .unwrap();
    core.restart_probe = Some(Arc::new(Probe(Mutex::new(Phase {
        name: "initial starts",
        began: Instant::now(),
        trace_from: 0,
        marks: Vec::new(),
        launches: Vec::new(),
    }))));
}

pub(super) fn phase(core: &Core, name: &'static str) {
    if let Some(probe) = &core.restart_probe {
        *probe.0.lock().unwrap() = Phase {
            name,
            began: Instant::now(),
            trace_from: core.trace.0.lock().unwrap().len(),
            marks: Vec::new(),
            launches: Vec::new(),
        };
    }
}

pub(super) fn mark(core: &Core, name: &str) {
    if let Some(probe) = &core.restart_probe {
        let mut phase = probe.0.lock().unwrap();
        let elapsed = phase.began.elapsed().as_millis();
        phase.marks.push((name.to_owned(), elapsed));
    }
}

pub(super) fn core_stopped(core: &Core) {
    if let Some(probe) = &core.restart_probe {
        mark(core, "previous core stopped");
        probe.0.lock().unwrap().trace_from = core.trace.0.lock().unwrap().len();
    }
}

pub(super) fn green(core: &Core) {
    if std::env::var_os("ADE_892_GREEN").is_some() {
        snapshot(core);
    }
}

pub(super) fn snapshot(core: &Core) {
    let Some(probe) = &core.restart_probe else {
        return;
    };
    let at = now();
    let (phase, elapsed, from, marks, launches) = {
        let phase = probe.0.lock().unwrap();
        (
            phase.name,
            phase.began.elapsed().as_millis(),
            phase.trace_from,
            phase.marks.clone(),
            phase.launches.clone(),
        )
    };
    let trace = core.trace.0.lock().unwrap()[from..].to_vec();
    let service = core.service.upgrade();
    let uptime = service
        .as_ref()
        .and_then(|service| parse_limit_timestamp(&service.status_data().core.started_at))
        .map(|started| at - started);
    eprintln!("ADE-892 {phase}: elapsed={elapsed}ms core_uptime={uptime:?}ms marks={marks:?}");
    let rows = service.map(|service| {
        let path = service.platform.paths.dirs().state.join("ade.sqlite3");
        drop(service);
        read_rows(&path, at)
    });
    let roles = match rows {
        Some(Ok(roles)) => roles,
        Some(Err(error)) => {
            eprintln!(
                "ADE-892 snapshot unavailable: SQLite code {:?}",
                error.sqlite_error_code()
            );
            Vec::new()
        }
        None => Vec::new(),
    };
    eprintln!("ADE-892 {phase}: {} launches", launches.len());
    for (elapsed, session) in launches {
        let role = roles
            .iter()
            .find(|row| row.session == Some(session))
            .map_or("unbound", |row| row.key.as_str());
        eprintln!("ADE-892 launch {elapsed}ms into phase role={role} fixture_session={session}");
    }
    for role in &roles {
        eprintln!("ADE-892 role={} {}", role.key, role.state);
    }
    for event in trace {
        if let Stage::Core(stage) = event.stage {
            let (id, detail) = event.tag.split_once('|').unwrap_or((&event.tag, ""));
            let role = roles
                .iter()
                .find(|row| row.id == id)
                .map_or("", |row| row.key.as_str());
            let detail = if stage.starts_with("ade892.") {
                detail
                    .split_whitespace()
                    .map(|word| {
                        if word.contains(['/', '\\', '@']) {
                            "<redacted>"
                        } else {
                            word
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            } else {
                String::new()
            };
            eprintln!(
                "ADE-892 trace +{}ms {stage} {role} {detail}",
                event.at.as_millis()
            );
        }
    }
}

struct RoleRow {
    id: String,
    key: String,
    session: Option<Uuid>,
    state: String,
}

fn read_rows(path: &Path, at: i64) -> rusqlite::Result<Vec<RoleRow>> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::ZERO)?;
    let mut rows = db.prepare(
        "SELECT r.id, r.key, coalesce(json_extract(r.session, '$.id'), e.session_id),
                json_object(
                  'role_state', r.state, 'terminal_state', t.state,
                  'generation', g.n, 'generation_state', g.state, 'end_reason', g.end_reason,
                  'episode_state', e.state, 'wait_reason', e.wait_reason, 'attempts', e.attempts,
                  'due_in_ms', e.due_at - ?1, 'wait_due_in_ms', e.wait_due_at - ?1,
                  'updated_ago_ms', ?1 - w.at, 'episode_closed_ago_ms', ?1 - e.closed_at,
                  'last_generation_started_ago_ms', ?1 - g.started_at,
                  'last_generation_ended_ago_ms', ?1 - g.ended_at)
         FROM roles r
         LEFT JOIN terminals t ON t.role_id = r.id
         LEFT JOIN generations g ON g.terminal_id = t.id AND g.n =
           (SELECT max(n) FROM generations WHERE terminal_id = t.id)
         LEFT JOIN recovery_episodes e ON e.rowid =
           (SELECT rowid FROM recovery_episodes WHERE role_id = r.id
            ORDER BY closed_at IS NULL DESC, opened_at DESC, rowid DESC LIMIT 1)
         LEFT JOIN probe_episode_writes w ON w.id = e.id
         WHERE r.key IN ('limited', 'works', 'stopped') ORDER BY r.key",
    )?;
    rows.query_map([at], |row| {
        let session: Option<String> = row.get(2)?;
        Ok(RoleRow {
            id: row.get(0)?,
            key: row.get(1)?,
            session: session.and_then(|session| Uuid::parse_str(&session).ok()),
            state: row.get(3)?,
        })
    })?
    .collect()
}
