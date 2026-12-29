use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    agents::standing,
    supervisor::timestamp,
    usage::forecast::RESET_TOLERANCE_MS,
    wire::{
        accounts::{AccountClient, parse_limit_timestamp},
        agents::{
            AdapterCwd, RefusedAction, RefusedAsker, RefusedReason, RefusedRole, RefusedStart,
            SandboxMode,
        },
        common::Size,
        control::ControlStart,
        tasks::{TaskAssignArgs, TaskHolder, TaskRef, TaskState},
        terminals::State,
    },
};

use super::{
    Millis, Store, StoreError,
    entities::{read_many, read_one, sqlite_integer, unsigned},
};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Intent {
    pub client: AccountClient,
    pub cwd: AdapterCwd,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub size: Option<Size>,
    pub control: Option<ControlStart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<SandboxMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub project: String,
    pub key: String,
    pub role: Option<String>,
    pub generation: Option<u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct HeldTask {
    pub args: TaskAssignArgs,
    pub holder: TaskHolder,
    pub assignment: String,
}

impl HeldTask {
    pub(crate) fn capture(
        store: &Store,
        project: &str,
        args: &TaskAssignArgs,
        requester: &TaskHolder,
    ) -> Result<Option<Self>, StoreError> {
        let current = current_holder(store, project, &args.task_id)?;
        Ok(current
            .filter(|current| &current.holder == requester)
            .map(|current| {
                let mut args = args.clone();
                args.same_maker = None;
                Self {
                    args,
                    holder: current.holder,
                    assignment: current.assignment_id,
                }
            }))
    }

    fn current(&self, store: &Store, project: &str) -> Result<bool, StoreError> {
        Ok(
            current_holder(store, project, &self.args.task_id)?.is_some_and(|current| {
                current.assignment_id == self.assignment && current.holder == self.holder
            }),
        )
    }
}

fn current_holder(
    store: &Store,
    project: &str,
    task_id: &str,
) -> Result<Option<crate::wire::tasks::TaskCurrentHolder>, StoreError> {
    Ok(store
        .task(&TaskRef::Id {
            task_id: task_id.into(),
        })?
        .filter(|task| task.summary.project_id == project && task.summary.state == TaskState::Open)
        .and_then(|task| task.summary.holder))
}

pub(crate) struct Refusal {
    pub id: String,
    pub target: Target,
    pub anchor: String,
    pub asker: RefusedAsker,
    pub action: RefusedAction,
    pub reason: RefusedReason,
    pub account: String,
    pub account_label: String,
    pub reset_anchor: Option<Millis>,
    pub resets: Option<Millis>,
    pub at: Millis,
    pub reading: Option<Millis>,
    pub relieved: Option<Millis>,
    pub dismissed: Option<Millis>,
    pub notified: Option<Millis>,
    pub title: Option<String>,
    pub intent: Option<Intent>,
    pub prompt: Option<String>,
    pub task: Option<HeldTask>,
}

impl Refusal {
    fn read(row: &rusqlite::Row<'_>) -> Result<Self, StoreError> {
        let value = |name| row.get::<_, Option<String>>(name);
        let task = if let Some(id) = value("task_id")? {
            let holder = row.get::<_, String>("task_holder_id")?;
            let holder = if row.get::<_, String>("task_holder_kind")? == "role" {
                TaskHolder::Role { role_id: holder }
            } else {
                TaskHolder::Cli { session: holder }
            };
            let mut task = json!({"task_id":id,"purpose":row.get::<_, String>("task_purpose")?});
            if let Some(note) = value("task_note")? {
                task["note"] = json!(note);
            }
            if let Some(id) = value("task_continues_assignment_id")? {
                task["continues"] = json!({
                    "assignment_id":id,"cause":row.get::<_, String>("task_continues_cause")?
                });
            }
            Some(HeldTask {
                args: serde_json::from_value(task)?,
                holder,
                assignment: row.get("task_holder_assignment_id")?,
            })
        } else {
            None
        };
        Ok(Self {
            id: row.get("refusal_id")?,
            target: Target {
                project: row.get("project_id")?,
                key: row.get("role_key")?,
                role: row.get("role_id")?,
                generation: row
                    .get::<_, Option<i64>>("generation")?
                    .map(unsigned)
                    .transpose()?,
            },
            anchor: row.get("anchor_role_id")?,
            asker: RefusedAsker {
                role_id: row.get("asker_role_id")?,
                title: row.get("asker_title")?,
            },
            action: from_name(row.get("action")?)?,
            reason: from_name(row.get("reason")?)?,
            account: row.get("account_id")?,
            account_label: row.get("account_label")?,
            reset_anchor: row.get("reset_anchor_at")?,
            resets: row.get("resets_at")?,
            at: row.get("refused_at")?,
            reading: row.get("reading_at")?,
            relieved: row.get("relieved_at")?,
            dismissed: row.get("dismissed_at")?,
            notified: row.get("notified_at")?,
            title: value("new_role_title")?,
            intent: value("start_spec")?
                .map(|spec| serde_json::from_str(&spec))
                .transpose()?,
            prompt: value("first_prompt")?,
            task,
        })
    }

    pub(crate) fn launch_task(&self, store: &Store) -> Result<Option<&TaskAssignArgs>, StoreError> {
        let Some(task) = &self.task else {
            return Ok(None);
        };
        Ok(task
            .current(store, &self.target.project)?
            .then_some(&task.args))
    }

    pub(crate) fn prospective_start_is_current(&self, store: &Store) -> Result<bool, StoreError> {
        if self.dismissed.is_some() || self.intent.is_none() || self.target.role.is_some() {
            return Ok(false);
        }
        let current = store.refused_target(&self.target.project, &self.target.key)?;
        if current.role.is_none() {
            return Ok(true);
        }
        // A spawn can reserve a role and its tab before the process fails. The same
        // prospective line can still be used when that reserved role never ran.
        Ok(store.connection.query_row(
            "SELECT EXISTS (
                SELECT 1 FROM terminals t JOIN generations g ON g.terminal_id = t.id
                WHERE t.role_id = ?1 AND t.state IN ('exited', 'lost') AND t.closed_at IS NULL
                  AND g.n = t.generation AND g.end_reason = 'spawn_failed'
                  AND NOT EXISTS (
                      SELECT 1 FROM generations started
                      WHERE started.terminal_id = t.id AND started.process IS NOT NULL
                  )
             )",
            [&current.role],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn start(&self, store: &Store) -> Result<Option<Value>, StoreError> {
        let (Some(intent), Some(title)) = (&self.intent, &self.title) else {
            return Ok(None);
        };
        if !self.prospective_start_is_current(store)? {
            return Ok(None);
        }
        let mut start = json!({
            "refusal_id":self.id, "project_id":self.target.project,
            "role":{"key":self.target.key,"title":title},
            "client":intent.client, "account_id":self.account, "cwd":intent.cwd,
            "model":intent.model, "effort":intent.effort, "size":intent.size,
            "control":intent.control, "sandbox":intent.sandbox, "managed":intent.managed,
            "prompt":self.prompt, "task":self.launch_task(store)?
        });
        start
            .as_object_mut()
            .expect("start is an object")
            .retain(|_, value| !value.is_null());
        Ok(Some(start))
    }

    pub(crate) fn relieved(&self, store: &Store, at: Millis) -> Result<bool, StoreError> {
        if self.relieved.is_some_and(|relief| relief <= at)
            || self.resets.is_some_and(|reset| reset <= at)
        {
            return Ok(true);
        }
        let Some(row) = store.account(&self.account)? else {
            return Ok(false);
        };
        let Some(reading) = row.account.limits else {
            return Ok(false);
        };
        let evidence = store
            .limit_evidence_at(&self.account, &reading)?
            .filter(|evidence| *evidence <= at);
        Ok(standing::room_after_stop(
            &reading,
            evidence,
            self.at.max(self.reading.unwrap_or(0)),
        ))
    }

    pub(crate) fn view(
        &self,
        store: &Store,
        at: Millis,
        automatic: bool,
    ) -> Result<Option<RefusedStart>, StoreError> {
        if self.dismissed.is_some() {
            return Ok(None);
        }
        let tab = match self.target.role.as_deref() {
            None => None,
            Some(id) => {
                let Some(role) = store.role_row(id, false)? else {
                    return Ok(None);
                };
                role.terminal_id
                    .map(|id| store.terminal(&id))
                    .transpose()?
                    .flatten()
            }
        };
        if self.relieved_before_end(store, tab.as_ref())? {
            return Ok(None);
        }
        let running = tab.is_some_and(|tab| matches!(tab.state, State::Starting | State::Running));
        self.visible(store, at, running, automatic)
    }

    /// An ended generation cannot bring back a refusal that was already relieved while it ran.
    fn relieved_before_end(
        &self,
        store: &Store,
        tab: Option<&super::TerminalRecord>,
    ) -> Result<bool, StoreError> {
        let Some((tab, generation)) = tab.zip(self.target.generation) else {
            return Ok(false);
        };
        if matches!(tab.state, State::Starting | State::Running) {
            return Ok(false);
        }
        let Some(ended) = store
            .generation(&tab.id, generation)?
            .and_then(|row| row.ended_at)
            .filter(|ended| self.at < *ended)
        else {
            return Ok(false);
        };
        self.relieved(store, ended)
    }

    fn visible(
        &self,
        store: &Store,
        at: Millis,
        running: bool,
        automatic: bool,
    ) -> Result<Option<RefusedStart>, StoreError> {
        let relieved = self.relieved(store, at)?;
        Ok((!running || !relieved).then(|| RefusedStart {
            refusal_id: self.id.clone(),
            asker: self.asker.clone(),
            action: self.action,
            reason: self.reason,
            account_id: self.account.clone(),
            account_label: self.account_label.clone(),
            generation: self.target.generation,
            at: timestamp(self.at),
            resets_at: self.resets.map(timestamp),
            new_role: self.title.clone().map(|title| RefusedRole {
                key: self.target.key.clone(),
                title,
            }),
            can_start: relieved,
            needs_person: !running && !relieved && self.resets.is_none() && !automatic,
        }))
    }
}

fn from_name<T: DeserializeOwned>(name: String) -> Result<T, StoreError> {
    Ok(serde_json::from_value(Value::String(name))?)
}

fn name<T: Serialize>(value: T) -> Result<String, StoreError> {
    Ok(serde_json::to_value(value)?
        .as_str()
        .ok_or(StoreError::InvalidData("refusal enum"))?
        .into())
}

impl Store {
    fn has_refused_starts(&self) -> Result<bool, StoreError> {
        // An installed pre-join schema keeps its original behavior until the numbered upgrade.
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'role_start_refusals' AND type = 'table')",
            [], |row| row.get(0),
        )?)
    }

    pub(crate) fn refused_target(&self, project: &str, key: &str) -> Result<Target, StoreError> {
        let role = self
            .connection
            .query_row(
                "SELECT r.id, t.generation FROM roles r LEFT JOIN terminals t ON t.role_id = r.id
             WHERE r.project_id = ?1 AND r.key = ?2 AND r.removed_at IS NULL",
                [project, key],
                |row| Ok((row.get(0)?, row.get::<_, Option<i64>>(1)?)),
            )
            .optional()?;
        let (role, generation) =
            role.map_or((None, None), |(id, generation)| (Some(id), generation));
        Ok(Target {
            project: project.into(),
            key: key.into(),
            role,
            generation: generation.map(unsigned).transpose()?,
        })
    }

    pub(crate) fn refusal_anchors_for_account(
        &self,
        account: &str,
    ) -> Result<Vec<String>, StoreError> {
        if !self.has_refused_starts()? {
            return Ok(Vec::new());
        }
        read_many(
            &self.connection,
            "SELECT DISTINCT anchor_role_id FROM role_start_refusals
             WHERE account_id = ?1 AND dismissed_at IS NULL",
            [account],
            |row| row.get(0).map_err(StoreError::from),
        )
    }

    pub(crate) fn refusals(&self, anchor: Option<&str>) -> Result<Vec<Refusal>, StoreError> {
        if !self.has_refused_starts()? {
            return Ok(Vec::new());
        }
        let sql = if anchor.is_some() {
            "SELECT * FROM role_start_refusals WHERE anchor_role_id = ?1 AND dismissed_at IS NULL
             ORDER BY refused_at DESC, refusal_id DESC"
        } else {
            // The refresh pass also retires dismissed rows once the account has room.
            "SELECT * FROM role_start_refusals WHERE ?1 IS NULL
             ORDER BY refused_at DESC, refusal_id DESC"
        };
        read_many(&self.connection, sql, [anchor], Refusal::read)
    }

    pub(crate) fn visible_refusals(
        &self,
        anchor: &str,
        automatic: bool,
        at: Millis,
    ) -> Result<Vec<RefusedStart>, StoreError> {
        self.refusals(Some(anchor))?
            .into_iter()
            .filter_map(|row| {
                row.view(self, at, automatic && row.target.role.is_some())
                    .transpose()
            })
            .collect()
    }

    pub(crate) fn refusal_anchor(
        &self,
        project: &str,
        key: &str,
    ) -> Result<Option<String>, StoreError> {
        if !self.has_refused_starts()? {
            return Ok(None);
        }
        Ok(self.connection.query_row(
            "SELECT anchor_role_id FROM role_start_refusals WHERE project_id = ?1 AND role_key = ?2",
            [project, key],
            |row| row.get(0),
        ).optional()?)
    }

    pub(crate) fn refused_start(&self, id: &str) -> Result<Option<Refusal>, StoreError> {
        if !self.has_refused_starts()? {
            return Ok(None);
        }
        read_one(
            &self.connection,
            "SELECT * FROM role_start_refusals WHERE refusal_id = ?1",
            [id],
            Refusal::read,
        )
    }

    pub(crate) fn dismiss_refusal(&self, id: &str, at: Millis) -> Result<bool, StoreError> {
        Ok(self.connection.execute(
            "UPDATE role_start_refusals SET dismissed_at = ?2 WHERE refusal_id = ?1 AND dismissed_at IS NULL",
            params![id, at],
        )? == 1)
    }

    pub(crate) fn mark_refusal_relief(
        &self,
        row: &Refusal,
        at: Millis,
    ) -> Result<bool, StoreError> {
        let tab = row
            .target
            .role
            .as_ref()
            .map(|role| -> Result<_, StoreError> {
                self.role_row(role, false)?
                    .and_then(|role| role.terminal_id)
                    .map(|id| self.terminal(&id))
                    .transpose()
                    .map(Option::flatten)
            })
            .transpose()?
            .flatten();
        if row.dismissed.is_some()
            || tab
                .as_ref()
                .is_some_and(|tab| matches!(tab.state, State::Starting | State::Running))
            || row.relieved_before_end(self, tab.as_ref())?
        {
            return Ok(self.connection.execute(
                "DELETE FROM role_start_refusals WHERE refusal_id = ?1",
                [&row.id],
            )? == 1);
        }
        Ok(self.connection.execute(
            "UPDATE role_start_refusals SET relieved_at = ?2 WHERE refusal_id = ?1 AND relieved_at IS NULL",
            params![row.id, at],
        )? == 1)
    }

    pub(crate) fn claim_refusal_notice(&self, id: &str, at: Millis) -> Result<bool, StoreError> {
        Ok(self.connection.execute(
            "UPDATE role_start_refusals SET notified_at = ?2 WHERE refusal_id = ?1
             AND notified_at IS NULL AND dismissed_at IS NULL AND relieved_at IS NULL",
            params![id, at],
        )? == 1)
    }

    pub(crate) fn record_refusal(&self, mut refusal: Refusal) -> Result<bool, StoreError> {
        if !self.has_refused_starts()?
            || self.refused_target(&refusal.target.project, &refusal.target.key)? != refusal.target
            || !self
                .project(&refusal.target.project)?
                .is_some_and(|project| project.removed_at.is_none())
            || !self
                .role(&refusal.anchor)?
                .is_some_and(|role| role.project_id == refusal.target.project)
        {
            return Ok(false);
        }
        let Some(account) = self.account(&refusal.account)? else {
            return Ok(false);
        };
        if let Some(task) = &refusal.task
            && !task.current(self, &refusal.target.project)?
        {
            refusal.task = None;
        }
        refusal.account_label = account.account.label;
        refusal.reading = account
            .account
            .limits
            .as_ref()
            .and_then(|reading| parse_limit_timestamp(&reading.read_at));
        let previous = read_one(
            &self.connection,
            "SELECT * FROM role_start_refusals WHERE project_id = ?1 AND role_key = ?2",
            params![refusal.target.project, refusal.target.key],
            Refusal::read,
        )?;
        if let Some(previous) = previous {
            if previous.at > refusal.at {
                return Ok(false);
            }
            let same_reset = match (previous.reset_anchor, refusal.resets) {
                (None, None) => true,
                (Some(left), Some(right)) => left.abs_diff(right) <= RESET_TOLERANCE_MS,
                _ => false,
            };
            if previous.target.role == refusal.target.role
                && previous.action == refusal.action
                && previous.reason == refusal.reason
                && previous.account == refusal.account
                && same_reset
                && previous.relieved.is_none()
                && !previous.relieved(self, refusal.at)?
            {
                if previous.title == refusal.title
                    && previous.intent == refusal.intent
                    && previous.prompt == refusal.prompt
                    && previous.task == refusal.task
                {
                    refusal.id = previous.id;
                }
                refusal.reset_anchor = previous.reset_anchor;
                refusal.dismissed = previous.dismissed;
                refusal.notified = previous.notified;
            }
        }
        let task = refusal.task.as_ref();
        let (holder_kind, holder_id) = match task.map(|task| &task.holder) {
            Some(TaskHolder::Role { role_id }) => (Some("role"), Some(role_id)),
            Some(TaskHolder::Cli { session }) => (Some("cli"), Some(session)),
            None => (None, None),
        };
        let continues = task.and_then(|task| task.args.continues.as_ref());
        self.connection.execute(
            "INSERT OR REPLACE INTO role_start_refusals (
                project_id, role_key, role_id, anchor_role_id, generation, refusal_id,
                asker_role_id, asker_title, action, reason, account_id, account_label,
                reset_anchor_at, resets_at, refused_at, reading_at, relieved_at, dismissed_at,
                notified_at, new_role_title, start_spec, first_prompt,
                task_id, task_holder_assignment_id, task_holder_kind, task_holder_id,
                task_purpose, task_note, task_continues_assignment_id, task_continues_cause
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                NULL, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29
            )",
            params![
                refusal.target.project,
                refusal.target.key,
                refusal.target.role,
                refusal.anchor,
                refusal.target.generation.map(sqlite_integer).transpose()?,
                refusal.id,
                refusal.asker.role_id,
                refusal.asker.title,
                name(refusal.action)?,
                name(refusal.reason)?,
                refusal.account,
                refusal.account_label,
                refusal.reset_anchor,
                refusal.resets,
                refusal.at,
                refusal.reading,
                refusal.dismissed,
                refusal.notified,
                refusal.title,
                refusal
                    .intent
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                refusal.prompt,
                task.map(|task| &task.args.task_id),
                task.map(|task| &task.assignment),
                holder_kind,
                holder_id,
                task.map(|task| name(task.args.purpose)).transpose()?,
                task.and_then(|task| task.args.note.as_ref()),
                continues.map(|part| &part.assignment_id),
                continues.map(|part| name(part.cause)).transpose()?,
            ],
        )?;
        Ok(true)
    }
}

pub(crate) fn new_id() -> String {
    Uuid::now_v7().to_string()
}
