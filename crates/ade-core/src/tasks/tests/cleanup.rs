//! What a close leaves behind for the automatic cleanup of the task's folder (core-ipc.md 4.4.9).

use std::sync::{Mutex, mpsc::channel};

use super::*;

/// Git is asked for the folder only after the close was answered. Whatever becomes of that question,
/// the close stands. A list that was not read leaves no record, and a later pass writes it.
#[test]
fn a_close_does_not_wait_for_the_record_of_its_folder() {
    run(async {
        let core = Core::start();
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let root = core.root.path().canonicalize().unwrap();
        let (asked, was_asked) = channel();
        let (answer, answers) = channel::<Option<String>>();
        let answers = Mutex::new(answers);

        let paths = &core.service.platform.paths;
        let folder = root.join("topic");
        std::fs::create_dir(&folder).unwrap();
        let folder = paths.canonicalize(&folder).unwrap();
        let db = Connection::open(core.database()).unwrap();
        let tree = Uuid::now_v7().to_string();
        db.execute(
            "INSERT INTO worktrees (id, project_id, path, canonical_path, location, origin, branch,
                 state, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?3, 'sibling', 'ade', 'topic', 'ready', 1, 1)",
            params![tree, project, folder.to_string()],
        )
        .unwrap();
        let created = owner.create(&project, None).await;
        let task = result(&created)["task"]["id"].clone();
        // The create reads the project's origin, so this Git takes over only after it.
        core.machine.register_program(
            root.join("git-fixture"),
            Arc::new(move |ctx: ProcCtx, args| {
                if args.iter().any(|arg| arg == "worktree") && args.iter().any(|arg| arg == "list")
                {
                    asked.send(()).unwrap();
                    let answer = answers.lock().unwrap().recv_timeout(BOUND);
                    if let Ok(Some(list)) = answer {
                        let _ = ctx.write_out(list.as_bytes());
                        ctx.exit(0);
                        return;
                    }
                }
                ctx.exit(2);
            }),
        );
        db.execute(
            "UPDATE tasks SET worktree_id = ?1 WHERE id = ?2",
            params![tree, task.as_str()],
        )
        .unwrap();
        let record = || -> Option<Value> {
            let text: Option<String> = db
                .query_row(
                    "SELECT finished FROM worktrees WHERE id = ?1",
                    [&tree],
                    |row| row.get(0),
                )
                .unwrap();
            text.map(|text| serde_json::from_str(&text).unwrap())
        };
        // The record is written in the project's queue, so it is settled once a later turn begins.
        let main = paths.canonicalize(&root.join("shop")).unwrap();
        let common = paths.canonicalize(&root.join("shop/.git")).unwrap();
        let settled = || drop(core.service.repositories.enter(&common).unwrap());
        let close = json!({"task_id":task,"outcome":"abandoned"});

        // The answer is here while Git still owes its own, which is then a failure.
        let closed = owner
            .request("task.close", close.clone(), Some(Uuid::now_v7()))
            .await;
        assert_eq!(result(&closed)["task"]["state"], "closed");
        was_asked.recv_timeout(BOUND).unwrap();
        assert_eq!(record(), None);
        answer.send(None).unwrap();
        settled();
        assert_eq!(record(), None);

        let reopened = owner
            .request(
                "task.reopen",
                json!({"task_id":task,"why":"More work"}),
                Some(Uuid::now_v7()),
            )
            .await;
        assert_eq!(result(&reopened)["task"]["state"], "open");
        let closed = owner
            .request("task.close", close, Some(Uuid::now_v7()))
            .await;
        assert_eq!(result(&closed)["task"]["state"], "closed");
        was_asked.recv_timeout(BOUND).unwrap();
        let head = "1".repeat(40);
        answer
            .send(Some(format!(
                "worktree {main}\0HEAD {head}\0branch refs/heads/main\0\0\
                 worktree {folder}\0HEAD {head}\0branch refs/heads/topic\0\0"
            )))
            .unwrap();
        settled();
        let record = record().unwrap();
        let closed_at: i64 = db
            .query_row(
                "SELECT closed_at FROM tasks WHERE id = ?1",
                [task.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        let at = record["at"].as_i64().unwrap();
        assert!(at >= closed_at, "{record}");
        assert_eq!(
            record,
            json!({"task_id":task,"branch":"topic","head":head,"at":at})
        );
    });
}
