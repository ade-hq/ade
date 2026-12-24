//! What goes up when nobody answers or reads (tasks.md 3.6): the messages that wait, with the
//! steps their `raised` rows say were taken.

use rusqlite::{Row, params};
use serde::Deserialize;

use super::*;
use crate::wire::tasks::{TaskMailRaised, TaskRaisedTo};

/// Whether `m` is a question that is still open: nobody answered it, and the assignment that its
/// asker held as it asked has not ended. One from somebody who held none has only its answer. An
/// assignment that was given to another holder since is still the one the asker held.
macro_rules! open_question {
    () => {
        "(m.kind = 'question' AND m.answered_at IS NULL AND coalesce((
             SELECT max(held.ended_at IS NULL) FROM task_assignments held
             WHERE held.task_id = m.task_id AND held.started_at <= m.sent_at
                 AND (held.ended_at IS NULL OR held.ended_at >= m.sent_at)
                 AND (held.role_id = m.from_role_id
                     OR held.session = json_extract(m.from_actor, '$.session')
                     OR EXISTS (SELECT 1 FROM task_events moved
                         WHERE moved.task_id = m.task_id AND moved.kind = 'reassigned'
                             AND moved.at >= m.sent_at
                             AND json_extract(moved.data, '$.assignment_id') = held.id
                             AND (json_extract(moved.data, '$.from.role_id') = m.from_role_id
                                 OR json_extract(moved.data, '$.from.session')
                                     = json_extract(m.from_actor, '$.session'))))
         ), 1))"
    };
}
pub(super) use open_question;

/// Whether `m` has gone up to the person. A notice that was read and came once more is a new
/// matter, so the steps from before that do not count (`repeat_notices`).
macro_rules! raised_to_owner {
    () => {
        "EXISTS (SELECT 1 FROM task_events up WHERE up.task_id = m.task_id AND up.kind = 'raised'
             AND json_extract(up.data, '$.message_id') = m.id
             AND json_extract(up.data, '$.raised_to') = 'owner'
             AND up.at >= coalesce(json_extract(m.notice, '$.again_at'), 0))"
    };
}
pub(super) use raised_to_owner;

/// Whether `m` tells of an open task and its reader has not had it.
macro_rules! unread_event {
    () => {
        "(m.kind = 'notice' AND m.state IN ('queued', 'delivered')
             AND json_extract(m.notice, '$.event') IN ('hand_in', 'verdict', 'worker_stopped')
             AND EXISTS (SELECT 1 FROM tasks about WHERE about.id = m.task_id
                 AND about.state = 'open'))"
    };
}
pub(super) use unread_event;

/// The steps `m` has gone up, as `steps` reads them.
macro_rules! raised_steps {
    () => {
        "CASE WHEN m.kind IN ('question', 'notice') THEN (
             SELECT json_group_array(json_object('to', json_extract(step.data, '$.raised_to'),
                 'at', step.at, 'pm', json_extract(step.data, '$.to.role_id')))
             FROM task_events step WHERE step.task_id = m.task_id AND step.kind = 'raised'
                 AND json_extract(step.data, '$.message_id') = m.id
                 AND step.at >= coalesce(json_extract(m.notice, '$.again_at'), 0)) END AS raised"
    };
}
pub(super) use raised_steps;

#[derive(Deserialize)]
struct Step {
    to: TaskRaisedTo,
    at: Millis,
    /// The role that was asked at the step to the PM.
    pm: Option<String>,
}

fn steps(row: &Row<'_>) -> Result<(Option<Step>, Option<Step>), StoreError> {
    let steps: Vec<Step> = optional_json(row, "raised")?.unwrap_or_default();
    let (mut pm, mut owner) = (None, None);
    for step in steps {
        match step.to {
            TaskRaisedTo::Pm => pm = Some(step),
            TaskRaisedTo::Owner => owner = Some(step),
        }
    }
    Ok((pm, owner))
}

/// The last step of a message, for its readers.
pub(super) fn last_step(row: &Row<'_>) -> Result<Option<TaskMailRaised>, StoreError> {
    let (pm, owner) = steps(row)?;
    let asked = pm.as_ref().and_then(|step| step.pm.clone());
    Ok(owner.or(pm).map(|last| TaskMailRaised {
        to: last.to,
        at: timestamp(last.at),
        pm: asked,
    }))
}

/// A message that waits for the one it was sent to.
#[derive(Debug)]
pub(crate) struct Stuck {
    pub(crate) id: String,
    pub(crate) project_id: String,
    pub(crate) task_id: String,
    pub(crate) to: TaskHolder,
    /// The role that asks. `None` for a notice of the core.
    pub(crate) asker: Option<String>,
    pub(crate) assignment_id: Option<String>,
    pub(crate) sent_at: Millis,
    /// When its time began: as it was sent, or as it came once more.
    pub(crate) since: Millis,
    /// When a notice that had been read came once more.
    pub(crate) again_at: Option<Millis>,
    /// When the PM was told, and which role that was.
    pub(crate) pm_at: Option<Millis>,
    pub(crate) pm: Option<String>,
    pub(crate) owner_at: Option<Millis>,
}

fn stuck(row: &Row<'_>) -> Result<Stuck, StoreError> {
    let (pm, owner) = steps(row)?;
    let sent_at: Millis = row.get("sent_at")?;
    let again_at: Option<Millis> = row.get("again_at")?;
    Ok(Stuck {
        id: row.get("id")?,
        project_id: row.get("project_id")?,
        task_id: row.get("task_id")?,
        to: holder(row.get("to_role_id")?, row.get("to_session")?)?,
        asker: row.get("asker")?,
        assignment_id: row.get("assignment")?,
        sent_at,
        since: again_at.unwrap_or(sent_at),
        again_at,
        pm_at: pm.as_ref().map(|step| step.at),
        pm: pm.and_then(|step| step.pm),
        owner_at: owner.map(|step| step.at),
    })
}

/// Both lists are read at every tick of the mail with the store locked. Left to itself SQLite
/// walks all messages by their id, for the order; so each names where it starts.
const WAITING_QUESTIONS: &str = concat!(
    "SELECT m.id, m.project_id, m.task_id, m.to_role_id, m.to_session,
         m.sent_at, NULL AS again_at, m.from_role_id AS asker, a.id AS assignment, a.by_actor,
         p.role_id AS parent_role, p.session AS parent_session, ",
    raised_steps!(),
    " FROM task_assignments a
     CROSS JOIN messages m INDEXED BY messages_task
         ON m.task_id = a.task_id AND m.from_role_id = a.role_id
     JOIN projects ON projects.id = m.project_id
     LEFT JOIN task_assignments p ON p.id = a.parent_id
     WHERE a.ended_at IS NULL AND a.purpose IN ('work','review')
         AND m.kind = 'question' AND m.answered_at IS NULL AND m.sent_at >= a.started_at
         AND (m.to_role_id IS NOT NULL OR m.to_session IS NOT NULL)
         AND projects.agent_mode != 'single' AND projects.removed_at IS NULL
     ORDER BY m.id"
);

/// `messages_inbox` holds what is queued or delivered, whoever it is for.
const UNREAD_EVENTS: &str = concat!(
    "SELECT m.id, m.project_id, m.task_id, m.to_role_id, m.to_session, m.sent_at,
         json_extract(m.notice, '$.again_at') AS again_at, NULL AS asker,
         json_extract(m.notice, '$.assignment_id') AS assignment, ",
    raised_steps!(),
    " FROM messages m INDEXED BY messages_inbox JOIN projects ON projects.id = m.project_id
     WHERE m.state IN ('queued', 'delivered') AND ",
    unread_event!(),
    "    AND projects.agent_mode != 'single' AND projects.removed_at IS NULL
     ORDER BY m.id"
);

/// A generation of a role: its terminal, its number and its end.
pub(crate) type RoleGeneration = (String, u64, Option<Millis>);

impl Store {
    /// The open questions of workers and reviewers to the one who gave them the task, oldest
    /// first. The purposes are the ones a role has at most one open assignment of, so this starts
    /// from the few that run now.
    pub(crate) fn waiting_questions(&self) -> Result<Vec<Stuck>, StoreError> {
        let questions = read_many(&self.connection, WAITING_QUESTIONS, [], |row| {
            let by: TaskActor = from_json(row, "by_actor")?;
            let dispatcher = holder(row.get("parent_role")?, row.get("parent_session")?)
                .ok()
                .or_else(|| crate::tasks::chain::actor_holder(&by));
            Ok((stuck(row)?, dispatcher))
        })?;
        Ok(questions
            .into_iter()
            .filter(|(question, dispatcher)| dispatcher.as_ref() == Some(&question.to))
            .map(|(question, _)| question)
            .collect())
    }

    /// What happened to open tasks and was not read, oldest first.
    pub(crate) fn unread_events(&self) -> Result<Vec<Stuck>, StoreError> {
        read_many(&self.connection, UNREAD_EVENTS, [], stuck)
    }

    pub(crate) fn question_is_open(&self, id: &str) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            concat!(
                "SELECT EXISTS (SELECT 1 FROM messages m WHERE m.id = ?1 AND ",
                open_question!(),
                ")"
            ),
            [id],
            |row| row.get(0),
        )?)
    }

    /// The last reply to the question that does not answer it: somebody is on it.
    pub(crate) fn last_note_on(&self, question: &str) -> Result<Option<Millis>, StoreError> {
        Ok(self.connection.query_row(
            "SELECT max(reply.sent_at) FROM messages m
             JOIN messages reply ON reply.project_id = m.project_id AND reply.id > m.id
             WHERE m.id = ?1 AND reply.reply_to = m.id AND reply.kind <> 'answer'",
            [question],
            |row| row.get(0),
        )?)
    }

    /// The generations of the role that had not ended at `since`, newest first.
    pub(crate) fn generations_after(
        &self,
        role: &str,
        since: Millis,
    ) -> Result<Vec<RoleGeneration>, StoreError> {
        read_many(
            &self.connection,
            "SELECT g.terminal_id, g.n, g.ended_at FROM generations g
             JOIN terminals ON terminals.id = g.terminal_id
             WHERE terminals.role_id = ?1 AND (g.ended_at IS NULL OR g.ended_at > ?2)
             ORDER BY g.started_at DESC, g.n DESC",
            params![role, since],
            |row| Ok((row.get(0)?, unsigned(row.get(1)?)?, row.get(2)?)),
        )
    }
}

#[cfg(test)]
mod tests {
    use ade_platform::fake::{self, FakeConfig};

    use super::*;

    #[test]
    fn what_every_tick_reads_starts_from_what_waits_and_not_from_all_messages() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        for (sql, starts) in [
            (
                WAITING_QUESTIONS,
                &[
                    "SCAN a USING INDEX task_assignments_busy",
                    "SEARCH m USING INDEX messages_task (task_id=?)",
                ][..],
            ),
            (UNREAD_EVENTS, &["SCAN m USING INDEX messages_inbox"][..]),
        ] {
            let plan: Vec<String> = store
                .connection
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap()
                .query_map([], |row| row.get("detail"))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            for start in starts {
                assert!(plan.iter().any(|step| step == start), "{plan:#?}");
            }
            assert!(
                !plan.iter().any(|step| step.contains("autoindex_messages")),
                "{plan:#?}"
            );
        }
    }
}
