//! Durable hold state, exception consumption and append-only pick evidence.

use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use super::{
    EndReason, GenerationRecord, GenerationState, HandoverRecord, Millis, MoveRecord, Store,
    StoreError,
    entities::{enum_text, read_many, read_one, sqlite_integer, to_json, unsigned},
};
use crate::{
    supervisor::timestamp,
    wire::{
        accounts::MoveState,
        agents::AdapterHandoverPhase,
        common::{Error, is_code},
        pick::{
            DecisionRecord, DecisionResult, ExceptionRecord, HistoryArgs, HistoryEntry,
            HistoryPage, HistoryRecord, HoldRecord, LaunchState, OutcomeEvent,
        },
    },
};

/// What `pick_history.op_id` holds before the operation of a refused choice.
const REFUSED: &str = "refused:";

/// The unbroken run of a terminal's launches, up to its current one, on the account that one is on
/// (pick.md, "Who chose the account of a running agent").
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AccountStay {
    /// The launch before the stay, on another account or on none that ADE knows. 0 when there was
    /// none.
    pub(crate) after: u64,
    /// The newest decision of the plan for a launch of the stay. `None`: it chose for none.
    pub(crate) decision: Option<String>,
    /// When the current launch began.
    pub(crate) launched_at: Millis,
}

impl Store {
    pub fn pick_holds(&self, at: Millis) -> Result<(u64, Vec<HoldRecord>), StoreError> {
        let revision = self.connection.query_row(
            "SELECT revision FROM pick_hold_revision WHERE singleton = 1",
            [],
            |row| row.get(0),
        )?;
        let holds = read_many(
            &self.connection,
            "SELECT data FROM pick_holds
             WHERE lifted_at IS NULL AND until_ms > ?1
               AND seq = (SELECT MAX(seq) FROM pick_holds AS h WHERE h.account_id = pick_holds.account_id)
             ORDER BY account_id",
            [at],
            |row| super::entities::from_json(row, "data"),
        )?;
        Ok((unsigned(revision)?, holds))
    }

    pub(crate) fn latest_pick_hold(&self, account: &str) -> Result<Option<HoldRecord>, StoreError> {
        read_one(
            &self.connection,
            "SELECT data FROM pick_holds WHERE account_id = ?1 ORDER BY seq DESC LIMIT 1",
            [account],
            |row| super::entities::from_json(row, "data"),
        )
    }

    pub fn pick_exception(
        &self,
        project: &str,
        start: Uuid,
    ) -> Result<Option<ExceptionRecord>, StoreError> {
        read_one(
            &self.connection,
            "SELECT data FROM pick_exceptions WHERE project_id = ?1 AND start_op_id = ?2
               AND consumed_by IS NULL",
            params![project, start.to_string()],
            |row| super::entities::from_json(row, "data"),
        )
    }

    pub(crate) fn pick_exception_exists(
        &self,
        project: &str,
        start: &str,
    ) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM pick_exceptions WHERE project_id = ?1 AND start_op_id = ?2)",
            params![project, start],
            |row| row.get(0),
        )?)
    }

    /// The last choice made for a role, admitted or refused.
    pub(crate) fn last_pick(
        &self,
        project: &str,
        role: &str,
    ) -> Result<Option<DecisionRecord>, StoreError> {
        let record = read_one(
            &self.connection,
            "SELECT data FROM pick_history
             WHERE project_id = ?1 AND role_id = ?2 AND op_id IS NOT NULL
             ORDER BY seq DESC LIMIT 1",
            [project, role],
            |row| super::entities::from_json(row, "data"),
        )?;
        Ok(match record {
            Some(HistoryRecord::Decision(decision)) => Some(*decision),
            _ => None,
        })
    }

    /// The choice that a generation was started with, if the plan made one.
    pub(crate) fn pick_decision_of(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<Option<DecisionRecord>, StoreError> {
        let record = read_one(
            &self.connection,
            "SELECT data FROM pick_history
             WHERE op_id IS NOT NULL AND decision_id =
               (SELECT json_extract(launch, '$.decision_id') FROM generations
                WHERE terminal_id = ?1 AND n = ?2)",
            params![terminal, sqlite_integer(generation)?],
            |row| super::entities::from_json(row, "data"),
        )?;
        Ok(match record {
            Some(HistoryRecord::Decision(decision)) => Some(*decision),
            _ => None,
        })
    }

    /// A choice by its own ID. `None` also when its row has passed its retention.
    pub(crate) fn pick_decision(&self, id: &str) -> Result<Option<DecisionRecord>, StoreError> {
        let record = read_one(
            &self.connection,
            "SELECT data FROM pick_history WHERE op_id IS NOT NULL AND decision_id = ?1",
            [id],
            |row| super::entities::from_json(row, "data"),
        )?;
        Ok(match record {
            Some(HistoryRecord::Decision(decision)) => Some(*decision),
            _ => None,
        })
    }

    /// The stay of the launch that is the terminal's current one. `None` when there is no such launch.
    pub(crate) fn account_stay(
        &self,
        terminal: &str,
        generation: u64,
    ) -> Result<Option<AccountStay>, StoreError> {
        let row = self
            .connection
            .query_row(
                "WITH launches AS (
                   SELECT n, started_at, json_extract(launch, '$.account_id') AS account,
                          json_extract(launch, '$.decision_id') AS decision
                   FROM generations WHERE terminal_id = ?1 AND n <= ?2
                 ), stay AS (
                   SELECT own.started_at AS launched_at,
                          (SELECT COALESCE(MAX(n), 0) FROM launches
                           WHERE account IS NOT own.account) AS left_at
                   FROM launches AS own WHERE own.n = ?2
                 )
                 SELECT left_at, launched_at,
                        (SELECT decision FROM launches
                         WHERE n > left_at AND decision IS NOT NULL AND (SELECT decision FROM launches WHERE n = ?2) IS NOT NULL ORDER BY n ASC LIMIT 1)
                 FROM stay",
                params![terminal, sqlite_integer(generation)?],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        row.map(|(after, launched_at, decision)| {
            Ok(AccountStay {
                after: unsigned(after)?,
                decision,
                launched_at,
            })
        })
        .transpose()
    }

    /// The choice an operation was admitted with. A refused one is not found by its operation.
    pub fn pick_decision_for_op(&self, op: Uuid) -> Result<Option<DecisionRecord>, StoreError> {
        let record = read_one(
            &self.connection,
            "SELECT data FROM pick_history WHERE op_id = ?1",
            [op.to_string()],
            |row| super::entities::from_json(row, "data"),
        )?;
        match record {
            Some(HistoryRecord::Decision(decision)) => Ok(Some(*decision)),
            None => Ok(None),
            _ => Err(StoreError::InvalidData("invalid pick decision record")),
        }
    }

    pub fn pick_history(&self, args: &HistoryArgs) -> Result<HistoryPage, StoreError> {
        let limit = usize::from(args.limit.unwrap_or(25).clamp(1, 50));
        let after = args.after.unwrap_or_default().min(i64::MAX as u64) as i64;
        let mut entries = read_many(
            &self.connection,
            "SELECT seq, data FROM pick_history WHERE project_id = ?1 AND seq > ?2
               AND (?3 IS NULL OR task_id = ?3) AND (?4 IS NULL OR role_id = ?4)
             ORDER BY seq LIMIT ?5",
            params![
                args.project_id,
                after,
                args.task_id,
                args.role_id,
                (limit + 1) as i64
            ],
            |row| {
                Ok(HistoryEntry {
                    seq: unsigned(row.get(0)?)?,
                    entry: super::entities::from_json(row, "data")?,
                })
            },
        )?;
        let next = (entries.len() > limit).then(|| {
            entries.pop();
            entries[limit - 1].seq
        });
        Ok(HistoryPage { entries, next })
    }
}

pub(super) fn set_hold(
    db: &Connection,
    hold: &HoldRecord,
    until: Millis,
) -> Result<(), StoreError> {
    db.execute(
        "INSERT INTO pick_holds(id, account_id, until_ms, data) VALUES (?1, ?2, ?3, ?4)",
        params![hold.hold_id, hold.account_id, until, to_json(hold)?],
    )?;
    bump_hold_revision(db)
}

pub(super) fn lift_hold(db: &Connection, hold: &HoldRecord, at: Millis) -> Result<(), StoreError> {
    db.execute(
        "UPDATE pick_holds SET lifted_at = ?2, data = ?3 WHERE id = ?1",
        params![hold.hold_id, at, to_json(hold)?],
    )?;
    bump_hold_revision(db)
}

fn bump_hold_revision(db: &Connection) -> Result<(), StoreError> {
    db.execute("UPDATE pick_hold_revision SET revision = revision + 1", [])?;
    Ok(())
}

pub(super) fn record_exception(
    db: &Connection,
    record: &ExceptionRecord,
) -> Result<(), StoreError> {
    db.execute(
        "INSERT INTO pick_exceptions(id, project_id, start_op_id, data) VALUES (?1, ?2, ?3, ?4)",
        params![
            record.exception_id,
            record.project_id,
            record.start_op_id,
            to_json(record)?
        ],
    )?;
    Ok(())
}

pub(super) fn record_decision(
    db: &Connection,
    decision: &DecisionRecord,
) -> Result<(), StoreError> {
    let at = parse_at(&decision.at)?;
    let settled = matches!(decision.result, DecisionResult::Refused { .. });
    // A refused start leaves no receipt, so its operation can be sent again and admitted then.
    // The column is unique, and the plain id is kept for the choice that was admitted.
    let op_id = if settled {
        format!("{REFUSED}{}", decision.op_id)
    } else {
        decision.op_id.clone()
    };
    if settled
        && db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pick_history WHERE op_id = ?1)",
            [&op_id],
            |row| row.get(0),
        )?
    {
        return Ok(());
    }
    if let Some(parent) = &decision.parent_id {
        let valid: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM pick_history
               WHERE decision_id = ?1 AND project_id = ?2 AND op_id IS NOT NULL)",
            params![parent, decision.project_id],
            |row| row.get(0),
        )?;
        if !valid {
            return Err(StoreError::InvalidData("unknown pick parent"));
        }
    }
    if let (Some(exception), DecisionResult::Selected { selection }) =
        (&decision.exception_id, &decision.result)
    {
        let matching: Option<ExceptionRecord> = read_one(
            db,
            "SELECT data FROM pick_exceptions WHERE id = ?1 AND project_id = ?2
               AND start_op_id = ?3 AND consumed_by IS NULL",
            params![exception, decision.project_id, decision.op_id],
            |row| super::entities::from_json(row, "data"),
        )?;
        if !matching.is_some_and(|record| {
            record
                .tuple
                .runs(&selection.tuple, selection.tuple.effective())
        }) {
            return Err(StoreError::InvalidData(
                "pick exception no longer matches the start",
            ));
        }
        db.execute(
            "UPDATE pick_exceptions SET consumed_by = ?1 WHERE id = ?2",
            params![decision.decision_id, exception],
        )?;
    }
    db.execute(
        "INSERT INTO pick_history(decision_id, op_id, project_id, role_id, task_id, parent_id, at, settled, data)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            decision.decision_id, op_id, decision.project_id, decision.role_id,
            decision.task_id, decision.parent_id, at, settled,
            to_json(&HistoryRecord::Decision(Box::new(decision.clone())))?,
        ],
    )?;
    Ok(())
}

pub(super) fn record_outcome(db: &Connection, outcome: &OutcomeEvent) -> Result<(), StoreError> {
    let exists = db.execute(
        "INSERT INTO pick_history(decision_id, project_id, role_id, task_id, at, settled, data)
         SELECT decision_id, project_id, role_id, task_id, ?2, ?3, ?4
         FROM pick_history WHERE decision_id = ?1 AND op_id IS NOT NULL",
        params![
            outcome.decision_id,
            parse_at(&outcome.at)?,
            outcome.state.settled(),
            to_json(&HistoryRecord::Outcome(outcome.clone()))?
        ],
    )?;
    if exists == 0 {
        return Err(StoreError::InvalidData("unknown pick decision"));
    }
    Ok(())
}

/// A decision that has not settled, with the last that is known about it.
struct Open {
    decision_id: String,
    /// `None` right after the decision itself.
    last: Option<OutcomeEvent>,
}

fn open(db: &Connection, decision_id: String) -> Result<Option<Open>, StoreError> {
    let last = read_one(
        db,
        "SELECT settled, data FROM pick_history WHERE decision_id = ?1 ORDER BY seq DESC LIMIT 1",
        [&decision_id],
        |row| {
            Ok((
                row.get("settled")?,
                super::entities::from_json(row, "data")?,
            ))
        },
    )?;
    let last = match last {
        None | Some((true, _)) => return Ok(None),
        Some((false, HistoryRecord::Decision(_))) => None,
        Some((false, HistoryRecord::Outcome(last))) => Some(last),
    };
    Ok(Some(Open { decision_id, last }))
}

/// By the operation the choice was admitted with, or the core's own move or handover.
fn open_for_op(db: &Connection, op: &str) -> Result<Option<Open>, StoreError> {
    let id: Option<String> = db
        .query_row(
            "SELECT decision_id FROM pick_history WHERE op_id = ?1",
            [op],
            |row| row.get(0),
        )
        .optional()?;
    id.map_or(Ok(None), |id| open(db, id))
}

fn open_for_generation(
    db: &Connection,
    terminal: &str,
    n: u64,
) -> Result<Option<Open>, StoreError> {
    let id: Option<Option<String>> = db
        .query_row(
            "SELECT json_extract(launch, '$.decision_id') FROM generations
             WHERE terminal_id = ?1 AND n = ?2",
            params![terminal, sqlite_integer(n)?],
            |row| row.get(0),
        )
        .optional()?;
    id.flatten().map_or(Ok(None), |id| open(db, id))
}

impl Open {
    fn follow(
        self,
        db: &Connection,
        state: LaunchState,
        reason: Option<String>,
        at: Millis,
    ) -> Result<(), StoreError> {
        // The rows that tell this are written again for other reasons too.
        if self.last.as_ref().is_some_and(|last| last.state == state) {
            return Ok(());
        }
        let (mut generation, assignment_id) = self
            .last
            .map_or((None, None), |last| (last.generation, last.assignment_id));
        // The number it was admitted for goes to the next start when it never got there.
        if state.settled()
            && let Some(n) = generation
        {
            let started: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM generations
                 WHERE n = ?1 AND json_extract(launch, '$.decision_id') = ?2)",
                params![sqlite_integer(n)?, self.decision_id],
                |row| row.get(0),
            )?;
            generation = generation.filter(|_| started);
        }
        let event = OutcomeEvent {
            decision_id: self.decision_id,
            at: timestamp(at),
            state,
            generation,
            assignment_id,
            reason,
        };
        record_outcome(db, &event)
    }

    /// Only codes are kept: a message can hold a path or a vendor's words.
    fn fail(
        self,
        db: &Connection,
        code: &str,
        reasons: &[Option<&str>],
        at: Millis,
    ) -> Result<(), StoreError> {
        let state = match code {
            "interrupted" => LaunchState::Interrupted,
            // Something closed between the admission and the spawn (pick.md, Calling).
            "conflict" | "no_account" | "account_unusable" => LaunchState::Refused,
            _ => LaunchState::Failed,
        };
        let reason = (reasons.iter().copied().flatten())
            .find(|reason| is_code(reason))
            .unwrap_or(code);
        self.follow(db, state, Some(reason.to_owned()), at)
    }

    fn fail_with(self, db: &Connection, failure: &Error, at: Millis) -> Result<(), StoreError> {
        let detail = |key: &str| failure.details.get(key).and_then(serde_json::Value::as_str);
        let reasons = [detail("platform_code"), detail("reason")];
        self.fail(db, &failure.code, &reasons, at)
    }
}

/// What a generation's own row says about the decision that started it.
pub(super) fn follow_generation(
    db: &Connection,
    record: &GenerationRecord,
) -> Result<(), StoreError> {
    let running = record.state == GenerationState::Running;
    if !running && record.ended_at.is_none() {
        return Ok(());
    }
    let Some(decision) = open_for_generation(db, &record.terminal_id, record.n)? else {
        return Ok(());
    };
    let Some(at) = record.ended_at else {
        return decision.follow(db, LaunchState::Spawned, None, record.started_at);
    };
    // It ended before its session was verified. Without this the decision would stay open, and
    // an open one is never deleted.
    let state = match record.end_reason {
        Some(EndReason::Exited | EndReason::SpawnFailed) => LaunchState::Failed,
        _ => LaunchState::Interrupted,
    };
    let reason = record.end_reason.map(enum_text).transpose()?;
    decision.follow(db, state, reason, at)
}

/// The adapter verified the session of this generation.
pub(super) fn follow_session(
    db: &Connection,
    terminal: &str,
    n: u64,
    at: Millis,
) -> Result<(), StoreError> {
    match open_for_generation(db, terminal, n)? {
        Some(decision) => decision.follow(db, LaunchState::Verified, None, at),
        None => Ok(()),
    }
}

pub(super) fn follow_operation(
    db: &Connection,
    op: Uuid,
    failure: &Error,
    at: Millis,
) -> Result<(), StoreError> {
    match open_for_op(db, &op.to_string())? {
        Some(decision) => decision.fail_with(db, failure, at),
        None => Ok(()),
    }
}

pub(super) fn follow_move(db: &Connection, record: &MoveRecord) -> Result<(), StoreError> {
    let done = record.state == MoveState::Done;
    if !done && record.failure.is_none() {
        return Ok(());
    }
    let op = record.op_id.map(|op| op.to_string());
    let Some(decision) = open_for_op(db, op.as_ref().unwrap_or(&record.move_id))? else {
        return Ok(());
    };
    match &record.failure {
        Some(failure) if !done => decision.fail_with(db, failure, record.updated_at),
        // The move checked that the session goes on there.
        _ => decision.follow(db, LaunchState::Verified, None, record.updated_at),
    }
}

pub(super) fn follow_handover(db: &Connection, record: &HandoverRecord) -> Result<(), StoreError> {
    use AdapterHandoverPhase as Phase;
    if record.unfinished() {
        return Ok(());
    }
    // One that nobody asked for has its own id; a recovery's attempt can make several.
    let decision = match open_for_op(db, &record.id)? {
        None => open_for_op(db, &record.op_id)?,
        own => own,
    };
    let Some(decision) = decision else {
        return Ok(());
    };
    let at = record.ended_at.unwrap_or(record.phase_started_at);
    match (&record.failure, record.phase) {
        (_, Phase::Done) => decision.follow(db, LaunchState::Spawned, None, at),
        (Some(failure), _) => decision.fail(db, &failure.code, &[failure.reason.as_deref()], at),
        (None, _) => decision.fail(db, "interrupted", &[Some("cancelled")], at),
    }
}

pub(super) fn retain(db: &Connection, cutoff: Millis) -> Result<(), StoreError> {
    db.execute(
        "WITH RECURSIVE retained(id) AS (
            SELECT decision_id FROM pick_history AS d
            WHERE d.op_id IS NOT NULL AND (EXISTS (SELECT 1 FROM tasks WHERE id = d.task_id) OR EXISTS (
                SELECT 1 FROM pick_history AS last
                WHERE last.seq = (SELECT MAX(seq) FROM pick_history WHERE decision_id = d.decision_id)
                   AND (last.settled = 0 OR last.at > ?1)))
            UNION
            SELECT parent_id FROM pick_history JOIN retained ON decision_id = retained.id
            WHERE parent_id IS NOT NULL
         )
         DELETE FROM pick_history WHERE decision_id NOT IN (SELECT id FROM retained)",
        [cutoff],
    )?;
    Ok(())
}

fn parse_at(at: &str) -> Result<Millis, StoreError> {
    chrono::DateTime::parse_from_rfc3339(at)
        .map(|time| time.timestamp_millis())
        .map_err(|_| StoreError::InvalidData("invalid pick timestamp"))
}

#[cfg(test)]
mod tests {
    use ade_platform::fake::{self, FakeConfig};

    use super::*;
    use crate::{
        pick::{ActivePolicy, Effort, Pool, Selection, SessionUse, Tuple},
        store::Change,
        supervisor::now,
        wire::{
            agents::AccountClient,
            pick::{AssignmentMethod, IntentLabel},
            tasks::TaskActor,
        },
    };

    #[test]
    fn pick_history_and_consumed_exception_survive_restart() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let paths = platform.paths.as_ref();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(paths, &guard).unwrap();
        let project = Uuid::now_v7().to_string();
        store.connection().execute(
            "INSERT INTO projects(id,key,name,path,canonical_path,file_id,common_dir,common_dir_file_id,state,added_at,updated_at)
             VALUES (?1,'sample','Sample','/sample','/sample','11:1','/sample/.git','11:2','ok',1,1)",
            [&project],
        ).unwrap();
        let start = Uuid::now_v7();
        let at = timestamp(now());
        let tuple = Tuple {
            client: AccountClient::ClaudeCode,
            model: "claude-fable-5-2".into(),
            effort: Some(Effort::High),
        };
        let exception = ExceptionRecord {
            exception_id: Uuid::now_v7().to_string(),
            project_id: project.clone(),
            start_op_id: start.to_string(),
            tuple: tuple.clone(),
            owner_words: "Use this model for this start.\nKeep the wording.".into(),
            said_at: at.clone(),
            recorder: TaskActor::Owner,
        };
        store
            .apply(&[Change::PutPickException(&exception)])
            .unwrap();
        assert_eq!(
            store.pick_exception(&project, start).unwrap(),
            Some(exception.clone())
        );
        let decision = DecisionRecord {
            decision_id: Uuid::now_v7().to_string(),
            at: at.clone(),
            op_id: start.to_string(),
            actor: TaskActor::Owner,
            project_id: project.clone(),
            worktree_id: None,
            role_id: None,
            task_id: None,
            subject: None,
            intent: IntentLabel::Override,
            parent_id: None,
            assignment: AssignmentMethod::Rule,
            requested_kind: None,
            effective_kind: None,
            risk: None,
            needs: Vec::new(),
            policy: ActivePolicy::release().revision().clone(),
            hold_revision: 0,
            plan_revision: 0,
            journal_revision: None,
            exception_id: Some(exception.exception_id),
            result: DecisionResult::Selected {
                selection: Selection {
                    tuple,
                    tier: None,
                    launch_effort: Some(Effort::High),
                    account_id: Uuid::now_v7().to_string(),
                    pool: Pool::Primary,
                    session: SessionUse::New,
                },
            },
            slowed_from: None,
            own: None,
            considered: Vec::new(),
            excluded_makers: Vec::new(),
        };
        let mut crossed = decision.clone();
        crossed.op_id = Uuid::now_v7().to_string();
        assert!(
            store
                .apply(&[Change::AppendPickDecision(&crossed)])
                .is_err()
        );
        assert!(store.pick_exception(&project, start).unwrap().is_some());

        let event = OutcomeEvent {
            decision_id: decision.decision_id.clone(),
            at,
            state: LaunchState::Verified,
            generation: Some(1),
            assignment_id: None,
            reason: None,
        };
        store
            .apply(&[
                Change::AppendPickDecision(&decision),
                Change::AppendPickOutcome(&event),
            ])
            .unwrap();
        drop(store);

        let store = Store::open(paths, &guard).unwrap();
        assert!(store.pick_exception(&project, start).unwrap().is_none());
        assert_eq!(
            store.pick_decision_for_op(start).unwrap(),
            Some(decision.clone())
        );
        let mut query = HistoryArgs {
            project_id: project,
            task_id: None,
            role_id: None,
            after: None,
            limit: Some(1),
        };
        let first = store.pick_history(&query).unwrap();
        assert_eq!(
            first.entries[0].entry,
            HistoryRecord::Decision(Box::new(decision))
        );
        query.after = first.next;
        assert!(query.after.is_some());
        assert_eq!(
            store.pick_history(&query).unwrap().entries[0].entry,
            HistoryRecord::Outcome(event)
        );
        query.role_id = Some(Uuid::now_v7().to_string());
        assert!(store.pick_history(&query).unwrap().entries.is_empty());
    }
}
