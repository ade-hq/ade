//! Rows of role mail and their delivery states (tasks.md 3.2).

use std::collections::BTreeMap;

use rusqlite::{Connection, Row, params};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::*;
use crate::wire::{
    agents::AccountClient,
    tasks::{MailListArgs, MailListResult, TaskMailDeliveryFailed, TaskMailSource},
};

/// A message is delivered this often without a confirmation before it fails.
const DELIVERIES: i64 = 3;
/// Rows of one `mail.list` page when the caller names no limit, and at most.
const LIST_LIMIT: u64 = 100;

// A launch holds the notice before any reader has had it. An idle wait can
// take the returned notice in the very same generation, with deliveries = 1.
pub(super) const LAUNCH_NOTICE: &str =
    "m.kind = 'notice' AND m.state = 'delivered' AND m.deliveries = 0
    AND json_extract(m.notice, '$.event') = 'dispatched'
    AND EXISTS (SELECT 1 FROM task_dispatch_queue q JOIN generations g ON g.op_id = q.launch_op_id
        WHERE q.state = 'admitted' AND q.assignment_id = json_extract(m.notice, '$.assignment_id')
          AND q.task_id = m.task_id AND q.target_role_id = m.to_role_id
          AND g.terminal_id = m.delivered_terminal_id AND g.n = m.delivered_generation)";

/// In the admission transaction the generation takes the notice along with its brief.
pub(super) fn reserve_launch_notice(
    connection: &Connection,
    dispatch: &str,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE messages AS m SET state = 'delivered',
             delivered_terminal_id = g.terminal_id, delivered_generation = g.n
         FROM task_dispatch_queue q JOIN generations g ON g.op_id = q.launch_op_id
         WHERE q.op_id = ?1 AND q.state = 'admitted' AND g.n = q.target_generation + 1
           AND m.task_id = q.task_id AND m.to_role_id = q.target_role_id
           AND m.kind = 'notice' AND m.state = 'queued'
           AND json_extract(m.notice, '$.event') = 'dispatched'
           AND json_extract(m.notice, '$.assignment_id') = q.assignment_id",
        [dispatch],
    )?;
    Ok(())
}

/// Identify the reservation before generation release clears its owner.
pub(super) fn launch_notice_id(
    connection: &Connection,
    terminal: &str,
    generation: i64,
) -> Result<Option<String>, StoreError> {
    read_one(
        connection,
        &format!(
            "SELECT m.id FROM messages m
                 WHERE m.delivered_terminal_id = ?1 AND m.delivered_generation = ?2
                   AND ({LAUNCH_NOTICE})"
        ),
        params![terminal, generation],
        |row| Ok(row.get(0)?),
    )
}

/// The assignment records start_failed. No reader took this notice.
pub(super) fn close_failed_launch(
    connection: &Connection,
    id: &str,
    assignment: &str,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE messages SET state = 'failed' WHERE id = ?1 AND state = 'queued'
             AND json_extract(notice, '$.assignment_id') = ?2",
        params![id, assignment],
    )?;
    Ok(())
}

/// A message as its readers get it.
pub(super) const MAIL: &str = concat!(
    "SELECT m.*, ",
    super::raised::raised_steps!(),
    " FROM messages_with_verdict m"
);

/// Ids of the messages that changed on this connection since the last take.
/// A temporary table and triggers, so no change of a delivery can be left
/// unpublished, and a rolled back one is not reported.
pub(in crate::store) const WATCH: &str = "
    CREATE TEMP TABLE mail_changes (id TEXT PRIMARY KEY);
    CREATE TEMP TRIGGER mail_changed AFTER UPDATE ON main.messages
    BEGIN INSERT OR IGNORE INTO mail_changes VALUES (new.id); END;
    CREATE TEMP TRIGGER mail_added AFTER INSERT ON main.messages
    WHEN new.kind <> 'notice' OR json_extract(new.notice, '$.event') IN ('mail_failed', 'answered')
    BEGIN INSERT OR IGNORE INTO mail_changes VALUES (new.id); END;";

#[derive(Debug)]
pub struct NewMail {
    pub(crate) id: String,
    pub(crate) project_id: String,
    pub(crate) task_id: Option<String>,
    pub(crate) from: TaskActor,
    pub(crate) owner_source: Option<TaskMailSource>,
    pub(crate) to: TaskMailbox,
    pub(crate) kind: TaskMailKind,
    pub(crate) text: String,
    pub(crate) reply_to: Option<String>,
    pub(crate) sent_at: Millis,
}

/// The existing author JSON also holds the optional source of owner mail.
/// Its actor keys stay compatible with older rows and readers.
#[derive(Serialize, Deserialize)]
struct MailAuthor {
    #[serde(flatten)]
    actor: TaskActor,
    #[serde(skip_serializing_if = "Option::is_none")]
    owner_source: Option<TaskMailSource>,
}

/// What a worker asked about its task.
pub(crate) struct OwnQuestion {
    pub(crate) open: bool,
    pub(crate) answered_at: Option<Millis>,
}

/// Whose unconfirmed messages a read is about.
#[derive(Clone, Copy)]
pub(crate) struct Inbox<'a> {
    pub(crate) project_id: &'a str,
    pub(crate) holder: &'a TaskHolder,
    pub(crate) task_id: Option<&'a str>,
}

pub(in crate::store) fn insert_mail(
    connection: &Connection,
    mail: &NewMail,
) -> Result<(), StoreError> {
    let (to_role, to_session) = match &mail.to {
        TaskMailbox::Role { role_id } => (Some(role_id), None),
        TaskMailbox::Cli { session } => (None, Some(session)),
        TaskMailbox::Owner => (None, None),
    };
    let from_role = match &mail.from {
        TaskActor::Role { role_id, .. } => Some(role_id),
        _ => None,
    };
    connection.execute(
        "INSERT INTO messages (id, project_id, task_id, origin_installation_id, from_actor,
             from_role_id, to_role_id, to_session, kind, text, reply_to, sent_at, state)
         VALUES (?1, ?2, ?3, (SELECT id FROM installation WHERE singleton = 1), ?4, ?5, ?6, ?7,
             ?8, ?9, ?10, ?11, 'queued')",
        params![
            mail.id,
            mail.project_id,
            mail.task_id,
            to_json(&MailAuthor {
                actor: mail.from.clone(),
                owner_source: mail.owner_source,
            })?,
            from_role,
            to_role,
            to_session,
            enum_text(mail.kind)?,
            mail.text,
            mail.reply_to,
            mail.sent_at,
        ],
    )?;
    let Some(replied) = &mail.reply_to else {
        return Ok(());
    };
    // A reply confirms the message for the one it was sent to. The PM and the owner may reply to a
    // question that went up to them (tasks.md 3.6), and it stays unread for the one who was asked.
    // An answer closes the question for everybody.
    let from_session = match &mail.from {
        TaskActor::Cli { session } => Some(session),
        _ => None,
    };
    let own: bool = connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM messages WHERE id = ?1 AND to_role_id IS ?2 AND to_session IS ?3)",
        params![replied, from_role, from_session],
        |row| row.get(0),
    )?;
    if own || mail.kind == TaskMailKind::Answer {
        acknowledge(connection, replied, mail.sent_at)?;
    }
    if mail.kind == TaskMailKind::Answer {
        connection.execute(
            "UPDATE messages SET answered_at = ?2
             WHERE id = ?1 AND kind = 'question' AND answered_at IS NULL",
            params![replied, mail.sent_at],
        )?;
    }
    Ok(())
}

pub(in crate::store) fn acknowledge(
    connection: &Connection,
    id: &str,
    at: Millis,
) -> Result<(), StoreError> {
    connection.execute(
        &format!(
            "UPDATE messages AS m SET state = 'acked', acked_at = ?2
         WHERE id = ?1 AND state IN ('queued', 'delivered') AND NOT ({LAUNCH_NOTICE})"
        ),
        params![id, at],
    )?;
    Ok(())
}

pub(in crate::store) fn clear_pending_document_mail(
    connection: &Connection,
    role: &str,
    keep: Option<&str>,
) -> Result<(), StoreError> {
    let prefix = crate::agents::role_profile::DOCUMENT_LANGUAGE_MAIL_PREFIX;
    connection.execute(
        "DELETE FROM messages WHERE to_role_id = ?1 AND kind = 'note'
              AND state = 'queued' AND deliveries = 0
              AND json_extract(from_actor, '$.kind') = 'core'
              AND substr(text, 1, length(?2)) = ?2
              AND text IS NOT ?3",
        params![role, prefix, keep],
    )?;
    Ok(())
}

/// None also for an event that only a newer adehq writes. Such a letter is read by its text, and
/// the letters beside it are read as well.
fn notice(row: &Row<'_>) -> Result<Option<TaskNotice>, StoreError> {
    #[derive(Deserialize)]
    struct Stored {
        event: String,
    }
    optional_json(row, "notice").or_else(|damaged| {
        let Ok(Some(Stored { event })) = optional_json(row, "notice") else {
            return Err(damaged);
        };
        match serde_json::from_value::<TaskNoticeEvent>(event.into()) {
            Ok(_) => Err(damaged),
            Err(_) => Ok(None),
        }
    })
}

/// The reach is the caller's to fill in: it depends on what runs now.
pub(super) fn row(row: &Row<'_>) -> Result<TaskMail, StoreError> {
    let time = |column: &str| -> Result<Option<String>, StoreError> {
        Ok(row.get::<_, Option<Millis>>(column)?.map(timestamp))
    };
    let author: MailAuthor = from_json(row, "from_actor")?;
    Ok(TaskMail {
        id: row.get("id")?,
        project_id: row.get("project_id")?,
        task_id: row.get("task_id")?,
        origin: TaskMailOrigin {
            installation_id: row.get("origin_installation_id")?,
        },
        from: author.actor,
        owner_source: author.owner_source,
        proposal_verdict: optional_json(row, "proposal_verdict")?,
        to: match (row.get("to_role_id")?, row.get("to_session")?) {
            (Some(role_id), _) => TaskMailbox::Role { role_id },
            (_, Some(session)) => TaskMailbox::Cli { session },
            _ => TaskMailbox::Owner,
        },
        kind: from_text(row, "kind")?,
        notice: notice(row)?,
        text: row.get("text")?,
        reply_to: row.get("reply_to")?,
        sent_at: timestamp(row.get("sent_at")?),
        raised: super::raised::last_step(row)?,
        delivery: TaskMailDelivery {
            state: from_text(row, "state")?,
            reach: TaskMailDeliveryReach::OnRead,
            deliveries: unsigned(row.get("deliveries")?)?,
            delivered_at: time("delivered_at")?,
            acked_at: time("acked_at")?,
            nudge: optional_json(row, "nudge")?,
            failed: row
                .get::<_, Option<String>>("failed")?
                .map(|_| from_text(row, "failed"))
                .transpose()?,
            kept: None,
        },
    })
}

impl Store {
    /// Check the newest owner mail in this generation's recent window. Selecting the
    /// row before interpreting its source lets computer and unknown supersede phone.
    pub(crate) fn recent_owner_phone_mail(
        &self,
        project: &str,
        role: &str,
        since: Millis,
        now: Millis,
    ) -> Result<bool, StoreError> {
        Ok(read_one(
            &self.connection,
            "SELECT coalesce(json_extract(from_actor, '$.owner_source') = 'phone', 0)
             FROM messages WHERE project_id = ?1 AND to_role_id = ?2
               AND sent_at >= ?3 AND sent_at <= ?4
               AND json_extract(from_actor, '$.kind') = 'owner'
             ORDER BY sent_at DESC, rowid DESC LIMIT 1",
            params![project, role, since, now],
            |row| Ok(row.get(0)?),
        )?
        .unwrap_or(false))
    }

    /// One letter of the core that stands beside no other change.
    pub(crate) fn put_mail(&self, mail: &NewMail) -> Result<(), StoreError> {
        insert_mail(&self.connection, mail)
    }

    pub(crate) fn mail(&self, id: &str) -> Result<Option<TaskMail>, StoreError> {
        read_one(
            &self.connection,
            &format!("{MAIL} WHERE id = ?1"),
            [id],
            row,
        )
    }

    /// Whether the core's own `text` waits unread in this role's mailbox.
    pub(crate) fn has_unread_note(&self, role: &str, text: &str) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM messages WHERE to_role_id = ?1 AND state = 'queued'
                 AND kind = 'note' AND json_extract(from_actor, '$.kind') = 'core' AND text = ?2)",
            [role, text],
            |row| row.get(0),
        )?)
    }

    /// Oldest first. With `unread`, only those no reader has had.
    pub(crate) fn mail_open(
        &self,
        inbox: Inbox<'_>,
        unread: bool,
        limit: u64,
        except: &[String],
    ) -> Result<Vec<TaskMail>, StoreError> {
        let (role, session) = holder_columns(Some(inbox.holder));
        let except = to_json(&except)?;
        read_many(
            &self.connection,
            &format!(
                "{MAIL} WHERE project_id = ?1 AND (to_role_id = ?2 OR to_session = ?3)
                     AND (?4 IS NULL OR task_id = ?4)
                     AND (state = 'queued' OR (state = 'delivered' AND NOT ?5 AND NOT ({LAUNCH_NOTICE})))
                     AND ((SELECT agent_mode FROM projects WHERE id = ?1) != 'single'
                          OR proposal_verdict IS NOT NULL
                          OR json_extract(notice, '$.event') = 'strictness_changed'
                          OR m.id IN (SELECT message_id FROM project_run_mail))
                     AND m.id NOT IN (SELECT value FROM json_each(?7))
                 ORDER BY m.id LIMIT ?6"
            ),
            params![
                inbox.project_id,
                role,
                session,
                inbox.task_id,
                unread,
                integer(limit.min(i64::MAX as u64))?,
                except
            ],
            row,
        )
    }

    pub(crate) fn managed_mail_notice(
        &self,
        project: &str,
        role: &str,
        except: &[String],
    ) -> Result<Option<String>, StoreError> {
        read_one(
            &self.connection,
            "SELECT id FROM messages WHERE project_id = ?1 AND to_role_id = ?2
                 AND state = 'queued' AND id NOT IN (SELECT value FROM json_each(?3))
             ORDER BY id LIMIT 1",
            params![project, role, to_json(&except)?],
            |row| Ok(row.get(0)?),
        )
    }

    pub(crate) fn mail_open_count(
        &self,
        inbox: Inbox<'_>,
        except: &[String],
    ) -> Result<u64, StoreError> {
        let (role, session) = holder_columns(Some(inbox.holder));
        let except = to_json(&except)?;
        unsigned(self.connection.query_row(
            &format!(
                "SELECT count(*) FROM messages_with_verdict m WHERE project_id = ?1
                 AND (to_role_id = ?2 OR to_session = ?3) AND (?4 IS NULL OR task_id = ?4)
                 AND state IN ('queued', 'delivered') AND NOT ({LAUNCH_NOTICE})
                 AND ((SELECT agent_mode FROM projects WHERE id = ?1) != 'single'
                      OR proposal_verdict IS NOT NULL
                      OR json_extract(notice, '$.event') = 'strictness_changed'
                      OR id IN (SELECT message_id FROM project_run_mail))
                 AND id NOT IN (SELECT value FROM json_each(?5))"
            ),
            params![inbox.project_id, role, session, inbox.task_id, except],
            |row| row.get::<_, i64>(0),
        )?)
    }

    /// Whether a task has a notice nobody read, other than those in `except`.
    pub(crate) fn mail_has_unread_notice(
        &self,
        inbox: Inbox<'_>,
        except: &[String],
    ) -> Result<bool, StoreError> {
        let (role, session) = holder_columns(Some(inbox.holder));
        let except = to_json(&except)?;
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE project_id = ?1
                 AND (to_role_id = ?2 OR to_session = ?3) AND task_id = ?4
                 AND kind = 'notice' AND state = 'queued'
                 AND id NOT IN (SELECT value FROM json_each(?5)))",
            params![inbox.project_id, role, session, inbox.task_id, except],
            |row| row.get(0),
        )?)
    }

    /// The unread `ci_final` notices of these results.
    pub(crate) fn mail_ci_notices(
        &self,
        inbox: Inbox<'_>,
        receipt_ids: &[String],
    ) -> Result<Vec<String>, StoreError> {
        let (role, session) = holder_columns(Some(inbox.holder));
        let receipts = to_json(&receipt_ids)?;
        read_many(
            &self.connection,
            "SELECT id FROM messages WHERE project_id = ?1
                 AND (to_role_id = ?2 OR to_session = ?3) AND state = 'queued'
                 AND kind = 'notice' AND json_extract(notice, '$.event') = 'ci_final'
                 AND json_extract(notice, '$.receipt_id') IN (SELECT value FROM json_each(?4))",
            params![inbox.project_id, role, session, receipts],
            |row| Ok(row.get(0)?),
        )
    }

    /// The questions of this role about the task (tasks.md 2.4): whether one waits for its answer,
    /// and when the last one got it.
    pub(crate) fn own_question(&self, task: &str, role: &str) -> Result<OwnQuestion, StoreError> {
        Ok(self.connection.query_row(
            "SELECT coalesce(max(answered_at IS NULL AND state <> 'failed'), 0), max(answered_at)
             FROM messages WHERE task_id = ?1 AND from_role_id = ?2 AND kind = 'question'",
            params![task, role],
            |row| {
                Ok(OwnQuestion {
                    open: row.get(0)?,
                    answered_at: row.get(1)?,
                })
            },
        )?)
    }

    /// The delivery condition of event.wait is about a reader, not a launch reservation.
    pub(crate) fn mail_delivery(&self, id: &str) -> Result<Option<TaskMail>, StoreError> {
        read_one(
            &self.connection,
            &format!("{MAIL} WHERE m.id = ?1 AND m.state <> 'queued' AND NOT ({LAUNCH_NOTICE})"),
            [id],
            row,
        )
    }

    /// Only the launch can confirm its handoff. An unconfirmed first turn
    /// returns the same letter to the ordinary inbox.
    pub(crate) fn settle_launch_notice(
        &mut self,
        terminal: &str,
        generation: u64,
        taken: bool,
        at: Millis,
    ) -> Result<bool, StoreError> {
        let generation = integer(generation)?;
        if !taken {
            let transaction = self.connection.transaction()?;
            let Some(id) = launch_notice_id(&transaction, terminal, generation)? else {
                return Ok(false);
            };
            release(&transaction, &[id], at)?;
            transaction.commit()?;
            return Ok(true);
        }
        let changed = self.connection.execute(
            &format!(
                "UPDATE messages AS m SET state = 'acked', acked_at = ?3,
                     deliveries = 1, delivered_at = ?3
                 WHERE m.delivered_terminal_id = ?1 AND m.delivered_generation = ?2
                   AND ({LAUNCH_NOTICE})"
            ),
            params![terminal, generation, at],
        )?;
        Ok(changed != 0)
    }

    /// The queued ones among `ids` reach a reader: a role's live generation,
    /// named here, or a session. A notice needs no confirmation, except one that a wait took
    /// while the agent stood `idle`: its text is not in the conversation yet (tasks.md 3.2).
    pub(crate) fn deliver_mail(
        &mut self,
        ids: &[String],
        generation: Option<(&str, u64)>,
        idle: bool,
        at: Millis,
    ) -> Result<(), StoreError> {
        let (terminal, number) = match generation {
            Some((terminal, number)) => (Some(terminal), Some(integer(number)?)),
            None => (None, None),
        };
        let transaction = self.connection.transaction()?;
        for id in ids {
            transaction.execute(
                "UPDATE messages SET deliveries = deliveries + 1, delivered_at = ?2,
                     delivered_terminal_id = ?3, delivered_generation = ?4,
                     state = iif(kind = 'notice' AND NOT ?5, 'acked', 'delivered'),
                     acked_at = iif(kind = 'notice' AND NOT ?5, ?2, acked_at)
                 WHERE id = ?1 AND state = 'queued'",
                params![id, at, terminal, number, idle],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn ack_mail(&mut self, ids: &[String], at: Millis) -> Result<(), StoreError> {
        let transaction = self.connection.transaction()?;
        for id in ids {
            acknowledge(&transaction, id, at)?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn mail_waits_for_retry(
        &self,
        id: &str,
        role: &str,
        terminal: &str,
        generation: u64,
    ) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE id = ?1 AND (
                (state = 'queued' AND to_role_id = ?2) OR
                (state = 'delivered' AND kind <> 'notice'
                 AND delivered_terminal_id = ?3 AND delivered_generation = ?4)))",
            params![id, role, terminal, integer(generation)?],
            |row| row.get(0),
        )?)
    }

    /// The agent ended a turn at `read` that began after these notices came: it has them now.
    /// Returns whether there were any.
    pub(crate) fn confirm_notices(
        &mut self,
        terminal: &str,
        generation: u64,
        read: Millis,
    ) -> Result<bool, StoreError> {
        let ids = read_many(
            &self.connection,
            &format!(
                "SELECT m.id FROM messages m JOIN terminals t ON t.role_id = m.to_role_id
             WHERE t.id = ?1 AND m.state = 'delivered' AND m.kind = 'notice'
                 AND m.delivered_terminal_id = ?1 AND m.delivered_generation = ?2
                 AND m.delivered_at < ?3 AND NOT ({LAUNCH_NOTICE}) ORDER BY m.id"
            ),
            params![terminal, integer(generation)?, read],
            |row| Ok(row.get::<_, String>(0)?),
        )?;
        if ids.is_empty() {
            return Ok(false);
        }
        self.ack_mail(&ids, read)?;
        Ok(true)
    }

    /// Deliveries that waited `lease_ms` for their confirmation. No time runs for a notice.
    pub(crate) fn expire_mail(&mut self, lease_ms: Millis, at: Millis) -> Result<(), StoreError> {
        let ids = read_many(
            &self.connection,
            "SELECT id FROM messages WHERE state = 'delivered' AND kind <> 'notice'
                 AND delivered_at <= ?1 ORDER BY id",
            [at.saturating_sub(lease_ms)],
            |row| Ok(row.get::<_, String>(0)?),
        )?;
        if ids.is_empty() {
            return Ok(());
        }
        let transaction = self.connection.transaction()?;
        release(&transaction, &ids, at)?;
        transaction.commit()?;
        Ok(())
    }

    /// The `ci_final` notices of results the same answer already carries.
    pub(crate) fn consume_ci_notices(
        &mut self,
        inbox: Inbox<'_>,
        receipt_ids: &[String],
        at: Millis,
    ) -> Result<(), StoreError> {
        let (role, session) = holder_columns(Some(inbox.holder));
        let receipts = to_json(&receipt_ids)?;
        self.connection.execute(
            "UPDATE messages SET state = 'acked', deliveries = deliveries + 1,
                 delivered_at = ?5, acked_at = ?5
             WHERE project_id = ?1 AND (to_role_id = ?2 OR to_session = ?3) AND state = 'queued'
                 AND kind = 'notice' AND json_extract(notice, '$.event') = 'ci_final'
                 AND json_extract(notice, '$.receipt_id') IN (SELECT value FROM json_each(?4))",
            params![inbox.project_id, role, session, receipts, at],
        )?;
        Ok(())
    }

    /// A role that was not removed: its key, displayed title and client.
    pub(crate) fn mail_role(
        &self,
        id: &str,
    ) -> Result<Option<(String, String, AccountClient)>, StoreError> {
        read_one(
            &self.connection,
            "SELECT key, COALESCE(legacy_title, title), client FROM roles WHERE id = ?1 AND removed_at IS NULL",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, from_text(row, "client")?)),
        )
    }

    /// The live generation of a role: its terminal and number.
    pub(crate) fn live_generation(&self, role: &str) -> Result<Option<(String, u64)>, StoreError> {
        read_one(
            &self.connection,
            "SELECT id, generation FROM terminals WHERE role_id = ?1 AND closed_at IS NULL
                 AND state IN ('starting', 'running')",
            [role],
            |row| Ok((row.get(0)?, unsigned(row.get(1)?)?)),
        )
    }

    pub(crate) fn role_queued_mail(&self, role: &str) -> Result<Vec<TaskMail>, StoreError> {
        read_many(
            &self.connection,
            &format!("{MAIL} WHERE to_role_id = ?1 AND state = 'queued'"),
            [role],
            row,
        )
    }

    pub(crate) fn has_unread_dispatch(&self, role: &str) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS (SELECT 1 FROM messages m
             JOIN task_assignments a ON a.id = json_extract(m.notice, '$.assignment_id')
             JOIN tasks t ON t.id = a.task_id
             WHERE m.to_role_id = ?1 AND m.state = 'queued' AND m.kind = 'notice'
               AND json_extract(m.notice, '$.event') = 'dispatched'
               AND a.role_id = ?1 AND a.ended_at IS NULL AND t.state = 'open')",
            [role],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn role_waits_for_answer(&self, role: &str) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            concat!(
                "SELECT EXISTS (SELECT 1 FROM messages m
                 WHERE m.from_role_id = ?1 AND m.state <> 'failed' AND ",
                super::raised::open_question!(),
                " AND (m.task_id IS NULL OR EXISTS (SELECT 1 FROM tasks t
                       WHERE t.id = m.task_id AND t.state = 'open')))"
            ),
            [role],
            |row| row.get(0),
        )?)
    }

    /// Recipients of unread notices from generations that were still open at `since`.
    pub(crate) fn unread_notice_recipients(
        &self,
        role: &str,
        since: Millis,
    ) -> Result<Vec<BTreeMap<String, TaskHolder>>, StoreError> {
        read_many(
            &self.connection,
            "SELECT json_extract(g.launch, '$.adapter.turn.told_roles') AS told_roles
             FROM generations g JOIN terminals t ON t.id = g.terminal_id
             WHERE t.role_id = ?1 AND (g.ended_at IS NULL OR g.ended_at > ?2)
               AND json_type(g.launch, '$.adapter.turn.told_roles') = 'object'
             ORDER BY g.started_at DESC, g.n DESC",
            params![role, since],
            |row| from_json(row, "told_roles"),
        )
    }

    pub(crate) fn mail_list(&self, args: &MailListArgs) -> Result<MailListResult, StoreError> {
        let (role, session) = holder_columns(args.holder.as_ref());
        let limit = args.limit.unwrap_or(LIST_LIMIT).clamp(1, LIST_LIMIT);
        let mut messages = read_many(
            &self.connection,
            concat!(
                "SELECT m.*, ",
                super::raised::raised_steps!(),
                " FROM messages_with_verdict m WHERE project_id = ?1
                     AND (?2 IS NULL OR task_id = ?2)
                     AND (?3 IS NULL OR to_role_id = ?3 OR from_role_id = ?3)
                     AND (?4 IS NULL OR to_session = ?4
                         OR json_extract(from_actor, '$.session') = ?4)
                     AND (?5 IS NULL OR ?5 = ((to_role_id IS NULL AND to_session IS NULL)
                         OR (kind = 'question' AND ",
                super::raised::raised_to_owner!(),
                ")))
                     AND (?6 IS NULL OR ?6 = ",
                super::raised::open_question!(),
                ")
                     AND (?9 IS NULL OR ?9 = (",
                super::raised::unread_event!(),
                " AND ",
                super::raised::raised_to_owner!(),
                "))
                     AND (?7 IS NULL OR id < ?7)
                 ORDER BY id DESC LIMIT ?8"
            ),
            params![
                args.project_id,
                args.task_id,
                role,
                session,
                args.to_owner,
                args.unanswered,
                args.before,
                integer(limit + 1)?,
                args.unread_raised,
            ],
            row,
        )?;
        let more = messages.len() as u64 > limit;
        messages.truncate(limit as usize);
        let next = more
            .then(|| messages.last().map(|message| message.id.clone()))
            .flatten();
        Ok(MailListResult { messages, next })
    }

    pub(crate) fn take_mail_changes(&self) -> Result<Vec<TaskMail>, StoreError> {
        let changed = read_many(
            &self.connection,
            &format!("{MAIL} WHERE m.id IN (SELECT id FROM mail_changes) ORDER BY m.id"),
            [],
            row,
        )?;
        // An idle core writes nothing.
        if !changed.is_empty() {
            self.connection.execute("DELETE FROM mail_changes", [])?;
        }
        Ok(changed)
    }
}

/// Unconfirmed deliveries go back to the queue, or fail after the third one. A notice never fails:
/// nobody would hear that it did. Its unconfirmed delivery does not count either, so that a fresh
/// session still hears it once more after the one that arrived.
pub(super) fn release(
    connection: &Connection,
    ids: &[String],
    at: Millis,
) -> Result<(), StoreError> {
    for id in ids {
        let used_up: bool = connection.query_row(
            "SELECT deliveries >= ?2 AND kind <> 'notice' FROM messages WHERE id = ?1",
            params![id, DELIVERIES],
            |row| row.get(0),
        )?;
        if used_up {
            fail(connection, id, TaskMailDeliveryFailed::NotAcknowledged, at)?;
        } else {
            // Only a launch reservation follows its assignment. A real reader's
            // delivery, even of the same notice, keeps its mailbox on release.
            connection.execute(
                &format!(
                    "WITH destination AS (
                         SELECT m.id, iif(a.id IS NULL, m.to_role_id, a.role_id) AS role_id,
                                iif(a.id IS NULL, m.to_session, a.session) AS session
                         FROM messages m LEFT JOIN task_assignments a
                           ON a.id = json_extract(m.notice, '$.assignment_id') AND ({LAUNCH_NOTICE})
                         WHERE m.id = ?1 AND m.state = 'delivered'
                     )
                     UPDATE messages AS m SET state = 'queued', delivered_at = NULL,
                         delivered_terminal_id = NULL, delivered_generation = NULL, nudge = NULL,
                         to_role_id = d.role_id, to_session = d.session,
                         deliveries = max(0, deliveries - (kind = 'notice'))
                     FROM destination d WHERE m.id = d.id"
                ),
                [id],
            )?;
        }
    }
    Ok(())
}

/// The message will not arrive. A role's or a session's sender hears of it,
/// except about a notice, so no failure causes another.
fn fail(
    connection: &Connection,
    id: &str,
    reason: TaskMailDeliveryFailed,
    at: Millis,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE messages SET state = 'failed', failed = ?2 WHERE id = ?1",
        params![id, enum_text(reason)?],
    )?;
    let Some(message) = read_one(connection, &format!("{MAIL} WHERE id = ?1"), [id], row)? else {
        return Ok(());
    };
    if message.kind == TaskMailKind::Notice {
        return Ok(());
    }
    let (role, session) = match &message.from {
        TaskActor::Role { role_id, .. } => (Some(role_id.as_str()), None),
        TaskActor::Cli { session } => (None, Some(session.as_str())),
        // The window shows the owner the message itself.
        TaskActor::Owner | TaskActor::Core => return Ok(()),
    };
    let to = match &message.to {
        TaskMailbox::Role { role_id } => read_one(
            connection,
            "SELECT key FROM roles WHERE id = ?1",
            [role_id],
            |row| Ok(row.get::<_, String>(0)?),
        )?
        .unwrap_or_else(|| "a role".into()),
        TaskMailbox::Cli { session } => session.clone(),
        TaskMailbox::Owner => "the owner".into(),
    };
    let reason = enum_text(reason)?;
    let notice = TaskNotice {
        queued_dispatch_id: None,
        error: None,
        subject: None,
        message_id: None,
        event: TaskNoticeEvent::MailFailed,
        n: None,
        assignment_id: None,
        receipt_id: None,
        result: Some(reason.clone()),
        run: None,
    };
    connection.execute(
        "INSERT INTO messages (id, project_id, task_id, origin_installation_id, from_actor,
             to_role_id, to_session, kind, notice, text, sent_at, state)
         SELECT ?1, ?2, ?3, (SELECT id FROM installation WHERE singleton = 1), ?4, ?5, ?6,
             'notice', ?7, ?8, ?9, 'queued'
         WHERE ?5 IS NULL OR EXISTS(SELECT 1 FROM roles WHERE id = ?5 AND removed_at IS NULL)",
        params![
            Uuid::now_v7().to_string(),
            message.project_id,
            message.task_id,
            to_json(&TaskActor::Core)?,
            role,
            session,
            to_json(&notice)?,
            format!("Your message {id} to {to} was not delivered: {reason}."),
            at,
        ],
    )?;
    Ok(())
}

/// What is left for a removed role, or for every role of a removed project,
/// will not arrive. Run after the roles are marked as removed, so none of them
/// is told.
pub(in crate::store) fn fail_removed_mail(
    connection: &Connection,
    at: Millis,
) -> Result<(), StoreError> {
    let ids = read_many(
        connection,
        "SELECT m.id FROM messages m JOIN roles r ON r.id = m.to_role_id
         WHERE m.state IN ('queued', 'delivered') AND r.removed_at IS NOT NULL ORDER BY m.id",
        [],
        |row| Ok(row.get::<_, String>(0)?),
    )?;
    for id in ids {
        fail(connection, &id, TaskMailDeliveryFailed::RoleRemoved, at)?;
    }
    Ok(())
}

/// The generation that had these ended before it confirmed them. What nobody read of a changed step
/// is over with it, since the next launch tells the step (strictness.md 5).
pub(super) fn release_generation(
    connection: &Connection,
    terminal: &str,
    generation: i64,
    at: Millis,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE messages SET state = 'acked', acked_at = ?3
         WHERE state IN ('queued', 'delivered') AND kind = 'notice'
             AND json_extract(notice, '$.event') = 'strictness_changed'
             AND to_role_id = (SELECT role_id FROM terminals WHERE id = ?1 AND generation = ?2)",
        params![terminal, generation, at],
    )?;
    let ids = read_many(
        connection,
        "SELECT id FROM messages WHERE state = 'delivered'
             AND delivered_terminal_id = ?1 AND delivered_generation = ?2 ORDER BY id",
        params![terminal, generation],
        |row| Ok(row.get::<_, String>(0)?),
    )?;
    release(connection, &ids, at)
}

/// A fresh session has nothing of the conversation before it. What the role's last generation was
/// told of its tasks shortly before its end comes once more, and only once (tasks.md 3.2). It
/// keeps when that was: the time to read it runs from there (tasks.md 3.6), and further fresh
/// starts leave it alone.
pub(in crate::store) fn repeat_notices(
    connection: &Connection,
    role: &str,
    within: Millis,
) -> Result<(), StoreError> {
    connection.execute(
        "UPDATE messages SET state = 'queued', acked_at = NULL, delivered_at = NULL,
             delivered_terminal_id = NULL, delivered_generation = NULL, nudge = NULL,
             notice = json_set(notice, '$.again_at', ?3)
         WHERE to_role_id = ?1 AND kind = 'notice' AND state = 'acked' AND deliveries = 1
             AND json_extract(notice, '$.event') IN ('hand_in', 'verdict', 'worker_stopped')
             AND EXISTS (
                 SELECT 1 FROM (
                     SELECT g.terminal_id, g.n, g.ended_at FROM generations g
                     JOIN terminals t ON t.id = g.terminal_id
                     WHERE t.role_id = ?1 AND g.ended_at IS NOT NULL
                     ORDER BY g.ended_at DESC, g.n DESC LIMIT 1
                 ) last WHERE last.terminal_id = delivered_terminal_id
                     AND last.n = delivered_generation AND delivered_at >= last.ended_at - ?2
             )",
        params![role, within, crate::supervisor::now()],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use ade_platform::fake::{self, FakeConfig};

    use super::*;

    /// Event: a new build turned out bad and somebody installed the one before it, while a letter
    /// with an event of the new one lies in a mailbox.
    #[test]
    fn a_notice_of_an_unknown_event_hides_no_letter() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        store
            .connection
            .execute_batch(
                "INSERT INTO projects (id,key,name,path,canonical_path,file_id,common_dir,
                     common_dir_file_id,state,added_at,updated_at,agent_mode)
                 VALUES ('p','shop','Shop','/shop','/shop','11:1','/shop/.git','11:2','ok',1,1,'team');
                 INSERT INTO roles (id,project_id,key,title,client,state,created_at,updated_at)
                 VALUES ('r','p','lead','Lead','codex','never_started',1,1);
                 INSERT INTO messages (id,project_id,origin_installation_id,from_actor,to_role_id,
                     kind,notice,text,sent_at,state)
                 VALUES ('1','p','i','{\"kind\":\"owner\"}','r','note',NULL,'First',1,'queued'),
                        ('2','p','i','{\"kind\":\"core\"}','r','notice',
                         '{\"event\":\"from_a_newer_build\",\"n\":null,\"assignment_id\":null,\"receipt_id\":null}',
                         'Second',2,'queued'),
                        ('3','p','i','{\"kind\":\"owner\"}','r','note',NULL,'Third',3,'queued');
                 UPDATE messages SET sent_at = sent_at + 1;",
            )
            .unwrap();
        let three = [
            ("First", TaskMailKind::Note),
            ("Second", TaskMailKind::Notice),
            ("Third", TaskMailKind::Note),
        ];
        let read = |letters: &[TaskMail]| {
            assert!(letters.iter().all(|letter| letter.notice.is_none()));
            let read = letters
                .iter()
                .map(|letter| (letter.text.clone(), letter.kind));
            assert_eq!(
                read.collect::<Vec<_>>(),
                three.map(|(text, kind)| (text.to_owned(), kind))
            );
        };
        let holder = TaskHolder::Role {
            role_id: "r".into(),
        };
        let inbox = Inbox {
            project_id: "p",
            holder: &holder,
            task_id: None,
        };
        read(&store.mail_open(inbox, false, 10, &[]).unwrap());
        read(&store.take_mail_changes().unwrap());
        assert!(store.take_mail_changes().unwrap().is_empty());

        // Any other damage is an error as before.
        for damaged in ["{}", "{\"event\":7}", "{\"event\":\"verdict\"}", "not JSON"] {
            let write = "UPDATE messages SET notice = ?1 WHERE id = '2'";
            store.connection.execute(write, [damaged]).unwrap();
            assert!(store.mail("2").is_err(), "{damaged}");
        }
    }
}
