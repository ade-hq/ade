//! The steps a project and its branches hold (strictness.md 8). A task keeps its own in its row.

use std::path::Path;

use rusqlite::{Connection, Row, params};
use uuid::Uuid;

use super::{
    Millis, RecoveryMail, Store, StoreError,
    entities::{from_json, optional_json, read_many, read_one, to_json, to_optional_json},
};
use crate::{
    strictness::{Heard, Link, Offer},
    wire::{
        strictness::Strictness,
        tasks::{TaskHolder, TaskNoticeEvent},
    },
};

impl Store {
    /// None also when the project does not exist.
    pub fn project_strictness(&self, project: &str) -> Result<Option<Strictness>, StoreError> {
        Ok(read_one(
            &self.connection,
            "SELECT strictness FROM projects WHERE id = ?1",
            [project],
            |row| optional_json(row, "strictness"),
        )?
        .flatten())
    }

    pub fn branch_strictness(
        &self,
        project: &str,
        branch: &str,
    ) -> Result<Option<Strictness>, StoreError> {
        read_one(
            &self.connection,
            "SELECT strictness FROM branch_strictness WHERE project_id = ?1 AND branch = ?2",
            [project, branch],
            |row| from_json(row, "strictness"),
        )
    }

    /// Every branch of a project that holds a step, by name.
    pub fn strict_branches(&self, project: &str) -> Result<Vec<(String, Strictness)>, StoreError> {
        read_many(
            &self.connection,
            "SELECT branch, strictness FROM branch_strictness WHERE project_id = ?1 ORDER BY branch",
            [project],
            |row| Ok((row.get("branch")?, from_json(row, "strictness")?)),
        )
    }

    /// What a parent task and every task above it chose, the topmost first.
    pub(crate) fn task_parents(&self, parent: Option<&str>) -> Result<Vec<Link>, StoreError> {
        let Some(parent) = parent else {
            return Ok(Vec::new());
        };
        read_many(
            &self.connection,
            "WITH RECURSIVE line(parent_id, target, strictness, depth) AS (
                 SELECT parent_id, target, strictness, 0 FROM tasks WHERE id = ?1
                 UNION ALL
                 SELECT t.parent_id, t.target, t.strictness, line.depth + 1
                 FROM tasks t JOIN line ON t.id = line.parent_id)
             SELECT target, strictness FROM line ORDER BY depth DESC",
            [parent],
            link,
        )
    }

    /// Whether a role ever got this task, or one below it, for `work`.
    pub(crate) fn given_out(&self, task: &str) -> Result<bool, StoreError> {
        Ok(self.connection.query_row(
            "WITH RECURSIVE below(id) AS (
                 VALUES (?1)
                 UNION SELECT t.id FROM tasks t JOIN below ON t.parent_id = below.id)
             SELECT EXISTS(SELECT 1 FROM task_assignments
                           WHERE purpose = 'work' AND task_id IN (SELECT id FROM below))",
            [task],
            |row| row.get(0),
        )?)
    }

    /// The open tasks that offer a commit, or those that offer this one of a project.
    pub(crate) fn task_offers(
        &self,
        commit: Option<(&str, &str)>,
    ) -> Result<Vec<Offer>, StoreError> {
        let (project, head) = commit.unzip();
        read_many(
            &self.connection,
            "SELECT project_id, head, parent_id, target, strictness FROM tasks
             WHERE state = 'open' AND head IS NOT NULL
               AND (?1 IS NULL OR (project_id = ?1 AND head = ?2))",
            params![project, head],
            |row| {
                Ok(Offer {
                    project: row.get("project_id")?,
                    head: row.get("head")?,
                    parent: row.get("parent_id")?,
                    own: link(row)?,
                })
            },
        )
    }

    /// Where the person's settings files are. None for a store that no service opened.
    pub(crate) fn config_dir(&self) -> Option<&Path> {
        let paths = self.profile_paths.as_ref()?;
        Some(&paths.dirs().config)
    }

    /// The parent and the choice of the open task that a folder last worked on.
    pub(crate) fn folder_task(
        &self,
        worktree: &str,
    ) -> Result<Option<(Option<String>, Link)>, StoreError> {
        read_one(
            &self.connection,
            "SELECT parent_id, target, strictness FROM tasks
             WHERE worktree_id = ?1 AND state = 'open'
             ORDER BY updated_at DESC, id DESC LIMIT 1",
            [worktree],
            |row| Ok((row.get("parent_id")?, link(row)?)),
        )
    }

    /// The notice of a changed step that nobody has taken yet, and what its role last heard of. A
    /// role has one at most, since a newer change rewrites it.
    pub(crate) fn unread_step_change(
        &self,
        role: &str,
    ) -> Result<Option<(String, Vec<Heard>)>, StoreError> {
        read_one(
            &self.connection,
            "SELECT id, json_extract(notice, '$.was') AS was FROM messages
             WHERE to_role_id = ?1 AND state = 'queued' AND kind = 'notice'
                 AND json_extract(notice, '$.event') = 'strictness_changed'",
            [role],
            |row| Ok((row.get("id")?, from_json(row, "was")?)),
        )
    }

    /// Writes the notice of a role, or rewrites the one that is still `unread` under its id. `was`
    /// stays beside the notice, where no reader of the wire looks.
    pub(crate) fn put_step_change(
        &self,
        project: &str,
        role: &str,
        unread: Option<String>,
        was: &[Heard],
        text: &str,
        at: Millis,
    ) -> Result<(), StoreError> {
        let id = if let Some(id) = unread.filter(String::is_empty) {
            id
        } else {
            let id = Uuid::now_v7().to_string();
            let mail = RecoveryMail {
                id: id.clone(),
                project_id: project.into(),
                to: TaskHolder::Role {
                    role_id: role.into(),
                },
                event: TaskNoticeEvent::StrictnessChanged,
                text: text.into(),
                at,
            };
            super::recovery::put_mail(&self.connection, &mail)?;
            id
        };
        self.connection.execute(
            "UPDATE messages SET text = ?2, sent_at = ?3,
                 notice = json_set(notice, '$.was', json(?4)) WHERE id = ?1",
            params![id, text, at, to_json(&was)?],
        )?;
        Ok(())
    }

    /// The role is back at the step it last heard of, so there is nothing to tell.
    pub(crate) fn close_step_change(&self, id: &str, at: Millis) -> Result<(), StoreError> {
        super::tasks::acknowledge(&self.connection, id, at)
    }

    /// The roles that have not read the notice of a changed step.
    pub(crate) fn unread_step_changes(&self, project: &str) -> Result<Vec<String>, StoreError> {
        read_many(
            &self.connection,
            "SELECT DISTINCT to_role_id FROM messages
             WHERE project_id = ?1 AND to_role_id IS NOT NULL AND kind = 'notice'
                 AND state IN ('queued', 'delivered')
                 AND json_extract(notice, '$.event') = 'strictness_changed' ORDER BY to_role_id",
            [project],
            |row| Ok(row.get(0)?),
        )
    }
}

/// The columns `target` and `strictness` of a task.
pub(super) fn link(row: &Row<'_>) -> Result<Link, StoreError> {
    Ok(Link {
        target: optional_json(row, "target")?,
        strictness: optional_json(row, "strictness")?,
    })
}

/// `branch` none: the project's own step. `strictness` none takes the step away.
pub(super) fn put(
    connection: &Connection,
    project: &str,
    branch: Option<&str>,
    strictness: Option<&Strictness>,
) -> Result<(), StoreError> {
    match (branch, strictness) {
        (None, strictness) => connection.execute(
            "UPDATE projects SET strictness = ?2 WHERE id = ?1",
            params![project, to_optional_json(strictness)?],
        )?,
        (Some(branch), Some(strictness)) => connection.execute(
            "INSERT INTO branch_strictness (project_id, branch, strictness) VALUES (?1, ?2, ?3)
             ON CONFLICT (project_id, branch) DO UPDATE SET strictness = excluded.strictness",
            params![project, branch, to_json(strictness)?],
        )?,
        (Some(branch), None) => connection.execute(
            "DELETE FROM branch_strictness WHERE project_id = ?1 AND branch = ?2",
            [project, branch],
        )?,
    };
    Ok(())
}

#[cfg(test)]
mod tests {
    use ade_platform::fake::{self, FakeConfig};

    use super::*;
    use crate::{
        store::{
            Change,
            tasks::{TaskJournalEntry, TaskRecord},
        },
        wire::{
            strictness::{
                StrictnessCare, StrictnessCi, StrictnessReview, StrictnessStep, StrictnessTests,
                StrictnessValues,
            },
            tasks::{TaskActor, TaskEventData, TaskEventKind, TaskRef, TaskTarget},
        },
    };

    fn chosen(step: StrictnessStep) -> Strictness {
        Strictness {
            step,
            own: None,
            by: TaskActor::Owner,
            at: "2026-01-02T03:04:05.000Z".into(),
        }
    }

    fn with_store(check: impl FnOnce(&mut Store)) {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(root.path())).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut store = Store::open(platform.paths.as_ref(), &guard).unwrap();
        store
            .connection
            .execute_batch(
                "INSERT INTO projects (id,key,name,path,canonical_path,file_id,common_dir,
                     common_dir_file_id,state,added_at,updated_at)
                 VALUES ('p','shop','Shop','/shop','/shop','11:1','/shop/.git','11:2','ok',1,1),
                        ('q','blog','Blog','/blog','/blog','12:1','/blog/.git','12:2','ok',1,1);
                 INSERT INTO tasks (id,project_id,key,title,kind,state,last_step,created_by,
                     created_at,opened_at,updated_at)
                 VALUES ('t','p','SHOP-1','Page the journal','implementation','open','pm',
                     '{\"kind\":\"owner\"}',1,1,1);",
            )
            .unwrap();
        check(&mut store);
    }

    fn set(
        store: &mut Store,
        project: &str,
        branch: Option<&str>,
        strictness: Option<&Strictness>,
    ) {
        store
            .apply(&[Change::SetStrictness {
                project,
                branch,
                strictness,
            }])
            .unwrap();
    }

    fn task(store: &Store, id: &str) -> TaskRecord {
        store
            .task(&TaskRef::Id { task_id: id.into() })
            .unwrap()
            .unwrap()
    }

    #[test]
    fn a_project_and_each_branch_keep_their_own_step() {
        with_store(|store| {
            assert_eq!(store.project_strictness("p").unwrap(), None);
            assert!(store.strict_branches("p").unwrap().is_empty());

            let usual = chosen(StrictnessStep::Usual);
            let fast = chosen(StrictnessStep::Fast);
            let own = Strictness {
                own: Some(StrictnessValues {
                    tests: StrictnessTests::OwnChange,
                    review: StrictnessReview::Session,
                    rounds: 3,
                    care: StrictnessCare::Look,
                    ci: StrictnessCi::Skip,
                }),
                ..chosen(StrictnessStep::Own)
            };
            set(store, "p", None, Some(&usual));
            set(store, "p", Some("try"), Some(&fast));
            set(store, "p", Some("feature/journal"), Some(&usual));
            set(store, "p", Some("try"), Some(&own));
            assert_eq!(store.project_strictness("p").unwrap(), Some(usual.clone()));
            assert_eq!(
                store.strict_branches("p").unwrap(),
                [
                    ("feature/journal".to_owned(), usual.clone()),
                    ("try".to_owned(), own.clone())
                ]
            );
            // Another project and another spelling are other places.
            assert_eq!(store.project_strictness("q").unwrap(), None);
            assert_eq!(store.branch_strictness("q", "try").unwrap(), None);
            assert_eq!(store.branch_strictness("p", "Try").unwrap(), None);

            set(store, "p", None, None);
            assert_eq!(store.project_strictness("p").unwrap(), None);
            assert_eq!(store.branch_strictness("p", "try").unwrap(), Some(own));
            set(store, "p", Some("try"), None);
            assert_eq!(
                store.strict_branches("p").unwrap(),
                [("feature/journal".to_owned(), usual)]
            );
        });
    }

    #[test]
    fn a_task_keeps_its_own_target_and_step() {
        with_store(|store| {
            let entry = |kind| TaskJournalEntry {
                kind,
                by: TaskActor::Owner,
                at: 2,
                data: TaskEventData::default(),
            };
            let mut old = task(store, "t");
            assert_eq!((&old.own_target, &old.own_strictness), (&None, &None));

            let target = TaskTarget {
                branch: "try".into(),
                remote: None,
            };
            let mut new = old.clone();
            new.summary.id = "u".into();
            new.summary.key = "SHOP-2".into();
            new.own_target = Some(target.clone());
            new.own_strictness = Some(chosen(StrictnessStep::Fast));
            store
                .apply(&[Change::InsertTask(&new, 3, &entry(TaskEventKind::Created))])
                .unwrap();
            let created = task(store, "u");
            assert_eq!(created.own_target, Some(target.clone()));
            assert_eq!(created.own_strictness, new.own_strictness);
            assert_eq!(task(store, "t").own_target, None);

            old.own_target = Some(target.clone());
            old.own_strictness = Some(chosen(StrictnessStep::Careful));
            store
                .apply(&[Change::UpdateTask(&old, &entry(TaskEventKind::Updated))])
                .unwrap();
            let kept = task(store, "t");
            assert_eq!(kept.own_target, Some(target));
            assert_eq!(kept.own_strictness, old.own_strictness);

            old.own_target = None;
            old.own_strictness = None;
            store
                .apply(&[Change::UpdateTask(&old, &entry(TaskEventKind::Updated))])
                .unwrap();
            let cleared = task(store, "t");
            assert_eq!((cleared.own_target, cleared.own_strictness), (None, None));
        });
    }
}
