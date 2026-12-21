//! Protocol, journal and real Git output together. Only process supervision
//! and the local IPC transport are simulated by the platform fixture.
mod service_helpers;

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use ade_core::wire::tasks::{TaskDiffKind, TaskDiffResult, TaskDiffStatus};
use ade_platform::{IpcStream, fake::FakeConfig};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use service_helpers::{Core, hello};
use uuid::Uuid;

fn id() -> String {
    Uuid::now_v7().to_string()
}

fn command(root: &Path) -> Command {
    let mut git = Command::new("git");
    git.current_dir(root)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", root.join("absent-config"))
        .args([
            "-c",
            "user.name=Example",
            "-c",
            "user.email=git@example.invalid",
        ])
        .args(["-c", "core.autocrlf=false"]);
    git
}

fn git(root: &Path, args: &[&str]) -> String {
    let output = command(root).args(args).output().unwrap();
    assert!(output.status.success(), "fixture command {}", args[0]);
    String::from_utf8(output.stdout).unwrap().trim().into()
}

fn write(core: &Core, stream: &mut dyn IpcStream, op_id: &str, args: &Value) -> Value {
    core.write(
        stream,
        &json!({"t":"req","id":12,"op":"mail.send","op_id":op_id,"args":args}),
    );
    core.read(stream)
}

fn connect(core: &Core, features: &[&str]) -> Box<dyn IpcStream> {
    let mut stream = core.connect();
    let mut greeting = hello();
    greeting["features"] = json!(features);
    core.write(&mut *stream, &greeting);
    let welcome = core.read(&mut *stream);
    assert_eq!(welcome["t"], "welcome");
    assert_eq!(welcome["features"], json!(features));
    stream
}

struct JournalChange {
    db: PathBuf,
    sql: &'static str,
    id: String,
}

#[test]
fn reads_only_the_current_committed_subject_and_pins_mail_across_replay() {
    let scratch = tempfile::tempdir().unwrap();
    let (platform, machine) =
        ade_platform::fake::platform(FakeConfig::new(scratch.path())).unwrap();
    let repo = scratch.path().join("example");
    let tree = scratch.path().join("topic");
    let common = repo.join(".git");
    fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-b", "main"]);
    fs::write(repo.join("before name"), "unchanged\n").unwrap();
    fs::write(repo.join("removed"), "old\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-m", "initial"]);
    let base = git(&repo, &["rev-parse", "HEAD"]);
    git(&repo, &["worktree", "add", "-b", "topic", "../topic"]);
    fs::write(tree.join("parent"), "stacked\n").unwrap();
    git(&tree, &["add", "parent"]);
    git(&tree, &["commit", "-m", "parent"]);
    let parent_head = git(&tree, &["rev-parse", "HEAD"]);
    fs::rename(tree.join("before name"), tree.join("after name")).unwrap();
    fs::remove_file(tree.join("removed")).unwrap();
    fs::write(tree.join("added"), "line one\n").unwrap();
    fs::write(tree.join("image"), b"a\0b").unwrap();
    git(&tree, &["add", "-A"]);
    git(&tree, &["commit", "-m", "changes"]);
    let head = git(&tree, &["rev-parse", "HEAD"]);
    let admin = common.join("worktrees/topic");
    let move_tip = Arc::new(AtomicBool::new(false));
    let change = move_tip.clone();
    let change_journal = Arc::new(Mutex::new(None::<JournalChange>));
    let during_comparison = change_journal.clone();
    let comparison_reads = Arc::new(Mutex::new(None::<Vec<_>>));
    let observed_reads = comparison_reads.clone();
    let checkout = tree.clone();
    let program = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .find(|dir| dir.is_absolute())
        .unwrap()
        .join("git");
    // ProcCtx supplies the runner's environment but no cwd. Both checkouts
    // share the common directory, so metadata can be queried from the link.
    machine.register_program(
        program,
        Arc::new(move |ctx, args| {
            let env = ctx.environment();
            if let Some(reads) = observed_reads.lock().unwrap().as_mut() {
                let uses_comparison_environment = env.get(OsStr::new("GIT_NO_LAZY_FETCH"))
                    == Some(OsStr::new("1"))
                    && env.get(OsStr::new("GIT_NO_REPLACE_OBJECTS")) == Some(OsStr::new("1"))
                    && env.get(OsStr::new("GIT_ALLOW_PROTOCOL")) == Some(OsStr::new(""));
                let observes_branch = args.iter().any(|arg| arg == "symbolic-ref");
                let checks_unique_base = args.iter().any(|arg| arg == "merge-base")
                    && args.iter().any(|arg| arg == "--all");
                reads.push((
                    uses_comparison_environment,
                    observes_branch,
                    checks_unique_base,
                ));
            }
            let cwd = env
                .get(OsStr::new("GIT_DIR"))
                .map_or(checkout.as_path(), Path::new);
            let output = command(cwd).args(&args).envs(env.iter()).output().unwrap();
            if args.iter().any(|arg| arg == "diff-tree") && change.swap(false, Ordering::SeqCst) {
                git(&checkout, &["commit", "--allow-empty", "-m", "advanced"]);
            }
            if args.iter().any(|arg| arg == "symbolic-ref")
                && let Some(change) = during_comparison.lock().unwrap().take()
            {
                assert_eq!(
                    Connection::open(change.db)
                        .unwrap()
                        .execute(change.sql, [change.id])
                        .unwrap(),
                    1
                );
            }
            let _ = ctx.write_out(&output.stdout);
            ctx.exit(output.status.code().unwrap_or(1) as u32);
        }),
    );
    let mut core = Core::start(platform, machine.another_instance());
    let mut plain = core.connect();
    core.greet(&mut *plain);
    assert_eq!(
        core.wait_initialized(&mut *plain)["result"]["core"]["state"],
        "ready"
    );
    drop(plain);
    let mut legacy = connect(&core, &["agents", "tasks"]);
    let mut stream = connect(&core, &["agents", "tasks", "task_diff"]);
    let paths = &core.client.paths;
    let db = Connection::open(paths.dirs().state.join("ade.sqlite3")).unwrap();
    let project = id();
    let other = id();
    let task = id();
    let worktree = id();
    let policy = json!({
        "prefix":"APP","target":{"branch":"main","remote":null},"independence":"role",
        "max_review_rounds":2,"handin":{"pushed":false,"ci":{"mode":"none"}},
        "ci":{"mode":"none"},"refuse_attribution":false,"require_files_named":false
    });
    for (project_id, key) in [(&project, "example"), (&other, "other")] {
        let root = scratch.path().join(key);
        let dir = root.join(".git");
        fs::create_dir_all(&dir).unwrap();
        db.execute(
            "INSERT INTO projects (id,key,name,path,canonical_path,file_id,common_dir,
             common_dir_file_id,state,added_at,updated_at,agent_mode,task_policy)
             VALUES (?1,?2,?2,?3,?3,?4,?5,?6,'ok',1,1,'team',?7)",
            params![
                project_id,
                key,
                paths.canonicalize(&root).unwrap().as_str(),
                paths.file_id(&root).unwrap().as_str(),
                paths.canonicalize(&dir).unwrap().as_str(),
                paths.file_id(&dir).unwrap().as_str(),
                policy.to_string(),
            ],
        )
        .unwrap();
    }
    db.execute(
        "INSERT INTO worktrees (id,project_id,path,canonical_path,file_id,admin_dir,location,
         origin,branch,state,created_at,updated_at)
         VALUES (?1,?2,?3,?3,?4,?5,'sibling','ade','topic','ready',1,1)",
        params![
            worktree,
            project,
            paths.canonicalize(&tree).unwrap().as_str(),
            paths.file_id(&tree).unwrap().as_str(),
            paths.canonicalize(&admin).unwrap().as_str(),
        ],
    )
    .unwrap();
    db.execute(
        "INSERT INTO tasks (id,project_id,key,title,kind,state,last_step,created_by,created_at,
         opened_at,updated_at,worktree_id,branch,head) VALUES (?1,?2,'APP-1','Change',
         'implementation','open','review','{\"kind\":\"owner\"}',1,1,1,?3,'topic',?4)",
        params![task, project, worktree, head],
    )
    .unwrap();
    let args = json!({"project_id":project,"task_id":task,"base":base,"head":head});
    let diff = |stream: &mut dyn IpcStream, args: &Value| {
        core.request(stream, 2, "task.diff", args.clone())
    };
    assert_eq!(diff(&mut *legacy, &args)["error"]["code"], "unknown_op");
    let result = diff(&mut *stream, &args);
    let view: TaskDiffResult = serde_json::from_value(result["result"].clone()).unwrap();
    assert_eq!(view.task_id, task);
    assert_eq!(view.project_id, project);
    assert_eq!(view.base, base);
    assert_eq!(view.head, head);
    assert!(!view.truncated);
    assert_eq!(view.files.len(), 5);
    let file = |name: &str| {
        view.files
            .iter()
            .find(|f| f.new_path.as_ref().or(f.old_path.as_ref()).unwrap() == name)
            .unwrap()
    };
    assert_eq!(file("after name").status, TaskDiffStatus::Renamed);
    assert_eq!(file("after name").old_path.as_deref(), Some("before name"));
    assert!(file("image").binary && file("image").lines.is_empty());
    assert_eq!(file("added").status, TaskDiffStatus::Added);
    assert_eq!(file("added").lines[1].kind, TaskDiffKind::Add);
    assert_eq!(file("added").lines[1].new_line, Some(1));
    assert_eq!(file("removed").status, TaskDiffStatus::Deleted);
    assert_eq!(file("removed").lines[1].old_line, Some(1));
    fs::write(tree.join("added"), "uncommitted\n").unwrap();
    assert_eq!(diff(&mut *stream, &args)["result"], result["result"]);
    for (field, value, code) in [
        ("project_id", other, "permission_denied"),
        ("task_id", id(), "not_found"),
        ("head", base.clone(), "stale_head"),
        ("base", head.clone(), "conflict"),
        ("base", "HEAD~1".into(), "invalid_argument"),
        ("path", "added".into(), "invalid_argument"),
    ] {
        let mut wrong = args.clone();
        wrong[field] = json!(value);
        assert_eq!(diff(&mut *stream, &wrong)["error"]["code"], code);
    }
    let parent = id();
    db.execute(
        "INSERT INTO tasks (id,project_id,key,title,kind,state,last_step,created_by,created_at,
         opened_at,updated_at,head) VALUES (?1,?2,'APP-2','Parent','implementation','open',
         'lead','{\"kind\":\"owner\"}',1,1,1,?3)",
        params![parent, project, parent_head],
    )
    .unwrap();
    db.execute(
        "UPDATE tasks SET stacked_on=?1 WHERE id=?2",
        params![parent, task],
    )
    .unwrap();
    assert_eq!(diff(&mut *stream, &args)["error"]["code"], "conflict");
    let mut stacked = args.clone();
    stacked["base"] = json!(parent_head);
    let changes = diff(&mut *stream, &stacked);
    let files = changes["result"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 4);
    assert!(files.iter().all(|file| file["new_path"] != "parent"));
    db.execute("UPDATE tasks SET stacked_on=NULL", []).unwrap();
    git(&tree, &["switch", "-c", "wrong-branch"]);
    assert_eq!(diff(&mut *stream, &args)["error"]["code"], "unavailable");
    git(&tree, &["switch", "topic"]);
    git(&repo, &["branch", "same", &head]);
    db.execute(
        "UPDATE projects SET task_policy=json_set(task_policy,'$.target.branch','same')",
        [],
    )
    .unwrap();
    let mut empty = args.clone();
    empty["base"] = json!(head);
    let same = diff(&mut *stream, &empty);
    assert_eq!(same["result"]["files"], json!([]));
    assert_eq!(same["result"]["truncated"], false);
    db.execute(
        "UPDATE projects SET task_policy=?1 WHERE id=?2",
        params![policy.to_string(), project],
    )
    .unwrap();
    guarded_mail(&core, &db, &mut *stream, &mut *legacy, &args);
    move_tip.store(true, Ordering::SeqCst);
    assert_eq!(diff(&mut *stream, &args)["error"]["code"], "stale_head");
    assert_eq!(diff(&mut *stream, &args)["error"]["code"], "stale_head");
    db.execute("UPDATE tasks SET head=NULL", []).unwrap();
    assert_eq!(diff(&mut *stream, &args)["error"]["code"], "conflict");
    db.execute(
        "UPDATE tasks SET head=?1 WHERE id=?2",
        params![parent_head, parent],
    )
    .unwrap();
    unpinned_mail(&core, &db, &mut *stream, &tree, &args, &change_journal);

    // Start another unpinned assignment from the retained holder and current tip.
    let role: String = db
        .query_row("SELECT id FROM roles WHERE key='holder'", [], |row| {
            row.get(0)
        })
        .unwrap();
    let assignment = id();
    let current_head = git(&tree, &["rev-parse", "HEAD"]);
    db.execute(
        "UPDATE tasks SET head=?1 WHERE id=?2",
        params![current_head, task],
    )
    .unwrap();
    db.execute(
        "INSERT INTO task_assignments (id,task_id,role_id,purpose,attempt,by_actor,started_at)
         VALUES (?1,?2,?3,'lead',2,'{\"kind\":\"owner\"}',6)",
        params![assignment, task, role],
    )
    .unwrap();
    let isolated_mail = json!({
        "project_id":project,"task_id":task,
        "to":{"kind":"role","role_id":role},"text":"Check the example label",
        "expected_task":{"assignment_id":assignment,"base":base,"head":current_head}
    });
    *comparison_reads.lock().unwrap() = Some(Vec::new());
    let sent = write(&core, &mut *stream, &id(), &isolated_mail);
    let reads = comparison_reads.lock().unwrap().take().unwrap();
    assert_eq!(sent["result"]["message"]["to"]["role_id"], role);
    assert_eq!(reads.iter().filter(|read| read.1).count(), 2);
    assert_eq!(reads.iter().filter(|read| read.2).count(), 1);
    assert!(reads.iter().all(|read| read.0));

    drop(legacy);
    drop(db);
    core.stop(&mut *stream);
}

fn unpinned_mail(
    core: &Core,
    db: &Connection,
    stream: &mut dyn IpcStream,
    tree: &Path,
    args: &Value,
    change_journal: &Mutex<Option<JournalChange>>,
) {
    let task = args["task_id"].as_str().unwrap();
    let project = args["project_id"].as_str().unwrap();
    let base = args["base"].as_str().unwrap();
    let head = git(tree, &["rev-parse", "HEAD"]);
    let role = id();
    let assignment = id();
    db.execute("UPDATE tasks SET head=?1 WHERE id=?2", params![head, task])
        .unwrap();
    db.execute(
        "INSERT INTO roles (id,project_id,key,title,client,state,created_at,updated_at,seat)
         VALUES (?1,?2,'holder','Holder','codex','never_started',1,1,'worker')",
        params![role, project],
    )
    .unwrap();
    db.execute(
        "INSERT INTO task_assignments (id,task_id,role_id,purpose,attempt,by_actor,started_at)
         VALUES (?1,?2,?3,'lead',1,'{\"kind\":\"owner\"}',3)",
        params![assignment, task, role],
    )
    .unwrap();
    let mail = json!({
        "project_id":project,"task_id":task,
        "to":{"kind":"role_key","key":"holder"},"text":"added, new line 1",
        "expected_task":{"assignment_id":assignment,"base":base,"head":head}
    });
    let read = |stream: &mut dyn IpcStream, head: &str| {
        core.request(
            stream,
            2,
            "task.diff",
            json!({
                "project_id":project,"task_id":task,"base":base,"head":head
            }),
        )
    };
    assert_eq!(read(stream, &head)["result"]["head"], head);
    for purpose in ["lead", "plan", "work"] {
        db.execute(
            "UPDATE task_assignments SET purpose=?1 WHERE id=?2",
            params![purpose, assignment],
        )
        .unwrap();
        let response = write(core, stream, &id(), &mail);
        assert_eq!(response["result"]["message"]["to"]["role_id"], role);
    }
    let (parent, parent_head): (String, String) = db
        .query_row("SELECT id,head FROM tasks WHERE key='APP-2'", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .unwrap();
    db.execute(
        "UPDATE tasks SET stacked_on=?1 WHERE id=?2",
        params![parent, task],
    )
    .unwrap();
    let mut stacked = mail.clone();
    stacked["expected_task"]["base"] = json!(parent_head);
    assert_eq!(
        write(core, stream, &id(), &stacked)["result"]["message"]["to"]["role_id"],
        role
    );
    db.execute("UPDATE tasks SET stacked_on=NULL WHERE id=?1", [task])
        .unwrap();
    let old_review: String = db
        .query_row(
            "SELECT id FROM task_assignments WHERE task_id=?1 AND purpose='review'",
            [task],
            |row| row.get(0),
        )
        .unwrap();
    let report = id();
    let review = id();
    db.execute(
        "INSERT INTO task_reports (id,task_id,sha256,bytes) VALUES (?1,?2,?3,0)",
        params![report, task, "0".repeat(64)],
    )
    .unwrap();
    // A review for this head with a different base must block the fallback.
    let subject = json!({"kind":"commit","base":head,"head":head});
    db.execute(
        "INSERT INTO review_receipts
         (id,task_id,assignment_id,round,subject,by_actor,vendors,author_vendors,verdict,report_id,at)
         VALUES (?1,?2,?3,1,?4,'{\"kind\":\"owner\"}','[]','[]','changes',?5,4)",
        params![review, task, old_review, subject.to_string(), report],
    )
    .unwrap();
    let count = |db: &Connection| {
        db.query_row("SELECT count(*) FROM messages", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap()
    };
    let before = count(db);
    assert_eq!(
        write(core, stream, &id(), &mail)["error"]["code"],
        "conflict"
    );
    let reviewed = json!({"kind":"commit","base":base,"head":head});
    db.execute(
        "UPDATE review_receipts SET subject=?1 WHERE id=?2",
        params![reviewed.to_string(), review],
    )
    .unwrap();
    git(tree, &["commit", "--allow-empty", "-m", "fix"]);
    // While the stored review still covers the recorded head it remains
    // authoritative. The journal advances to the fix before a new comment.
    let fixed = git(tree, &["rev-parse", "HEAD"]);
    db.execute("UPDATE tasks SET head=?1 WHERE id=?2", params![fixed, task])
        .unwrap();
    assert_eq!(read(stream, &fixed)["result"]["head"], fixed);
    let mut fresh = mail.clone();
    fresh["expected_task"]["head"] = json!(fixed);
    let mut obsolete_base = fresh.clone();
    obsolete_base["expected_task"]["base"] = json!(head);
    assert_eq!(
        write(core, stream, &id(), &obsolete_base)["error"]["code"],
        "conflict"
    );
    assert_eq!(
        write(core, stream, &id(), &mail)["error"]["code"],
        "conflict"
    );
    git(tree, &["branch", "-f", "same", &head]);
    db.execute(
        "UPDATE projects SET task_policy=json_set(task_policy,'$.target.branch','same') WHERE id=?1",
        [project],
    )
    .unwrap();
    assert_eq!(
        write(core, stream, &id(), &fresh)["error"]["code"],
        "conflict"
    );
    db.execute(
        "UPDATE projects SET task_policy=json_set(task_policy,'$.target.branch','main') WHERE id=?1",
        [project],
    )
    .unwrap();
    refuse_ambiguous_base(core, db, stream, tree, &fresh, base);
    let mut wrong_recipient = fresh.clone();
    wrong_recipient["to"]["key"] = json!("second");
    assert_eq!(
        write(core, stream, &id(), &wrong_recipient)["error"]["code"],
        "conflict"
    );
    db.execute(
        "UPDATE task_assignments SET purpose='review' WHERE id=?1",
        [&assignment],
    )
    .unwrap();
    assert_eq!(
        write(core, stream, &id(), &fresh)["error"]["code"],
        "conflict"
    );
    db.execute(
        "UPDATE task_assignments SET purpose='work' WHERE id=?1",
        [&assignment],
    )
    .unwrap();
    let change_on_read = |sql, id: &str| {
        *change_journal.lock().unwrap() = Some(JournalChange {
            db: db.path().unwrap().into(),
            sql,
            id: id.into(),
        });
    };
    change_on_read(
        "UPDATE task_assignments SET purpose='lead' WHERE id=?1",
        &assignment,
    );
    assert_eq!(
        write(core, stream, &id(), &fresh)["error"]["code"],
        "conflict"
    );
    assert!(change_journal.lock().unwrap().is_none());
    change_on_read(
        "UPDATE task_assignments SET role_id=(SELECT id FROM roles WHERE key='second') WHERE id=?1",
        &assignment,
    );
    assert_eq!(
        write(core, stream, &id(), &fresh)["error"]["code"],
        "conflict"
    );
    assert!(change_journal.lock().unwrap().is_none());
    db.execute(
        "UPDATE task_assignments SET role_id=?1 WHERE id=?2",
        params![role, assignment],
    )
    .unwrap();
    change_on_read(
        "UPDATE review_receipts SET subject=json_set(subject, '$.head',
            (SELECT head FROM tasks WHERE id=review_receipts.task_id)) WHERE id=?1",
        &review,
    );
    assert_eq!(
        write(core, stream, &id(), &fresh)["error"]["code"],
        "conflict"
    );
    assert!(change_journal.lock().unwrap().is_none());
    db.execute(
        "UPDATE review_receipts SET subject=?1 WHERE id=?2",
        params![reviewed.to_string(), review],
    )
    .unwrap();
    // The address stops resolving during Git observation, with the same holder.
    change_on_read("UPDATE roles SET key='spare' WHERE id=?1", &role);
    let unstable = write(core, stream, &id(), &fresh);
    assert_eq!(unstable["error"]["code"], "not_found");
    assert!(change_journal.lock().unwrap().is_none());
    db.execute("UPDATE roles SET key='holder' WHERE id=?1", [&role])
        .unwrap();
    assert_eq!(count(db), before);
    let op = id();
    let mut duplicate = connect(core, &["agents", "tasks", "task_diff"]);
    let request = json!({"t":"req","id":12,"op":"mail.send","op_id":op,"args":fresh});
    core.write(stream, &request);
    core.write(&mut *duplicate, &request);
    let sent = core.read(stream);
    assert_eq!(sent["result"]["message"]["to"]["role_id"], role);
    assert_eq!(core.read(&mut *duplicate)["result"], sent["result"]);
    git(tree, &["commit", "--allow-empty", "-m", "move after send"]);
    assert_eq!(
        write(core, stream, &id(), &fresh)["error"]["code"],
        "stale_head"
    );
    db.execute(
        "UPDATE task_assignments SET ended_at=5 WHERE id=?1",
        [&assignment],
    )
    .unwrap();
    assert_eq!(
        write(core, stream, &id(), &fresh)["error"]["code"],
        "conflict"
    );
    assert_eq!(write(core, stream, &op, &fresh)["result"], sent["result"]);
    assert_eq!(count(db), before + 1);
}

fn refuse_ambiguous_base(
    core: &Core,
    db: &Connection,
    stream: &mut dyn IpcStream,
    tree: &Path,
    mail: &Value,
    base: &str,
) {
    let project = mail["project_id"].as_str().unwrap();
    let task = mail["task_id"].as_str().unwrap();
    let head = mail["expected_task"]["head"].as_str().unwrap();
    let contents = git(tree, &["rev-parse", "HEAD^{tree}"]);
    let side = git(tree, &["commit-tree", &contents, "-p", base, "-m", "side"]);
    let topic = git(
        tree,
        &[
            "commit-tree",
            &contents,
            "-p",
            head,
            "-p",
            &side,
            "-m",
            "topic merge",
        ],
    );
    let target = git(
        tree,
        &[
            "commit-tree",
            &contents,
            "-p",
            &side,
            "-p",
            head,
            "-m",
            "target merge",
        ],
    );
    let bases = git(tree, &["merge-base", "--all", &topic, &target]);
    assert_eq!(bases.lines().count(), 2);
    let displayed = git(tree, &["merge-base", &topic, &target]);
    git(tree, &["branch", "-f", "same", &target]);
    git(tree, &["reset", "--soft", &topic]);
    db.execute("UPDATE tasks SET head=?1 WHERE id=?2", params![topic, task])
        .unwrap();
    db.execute(
        "UPDATE projects SET task_policy=json_set(task_policy,'$.target.branch','same') WHERE id=?1",
        [project],
    )
    .unwrap();
    let mut request = mail.clone();
    request["expected_task"]["base"] = json!(displayed);
    request["expected_task"]["head"] = json!(topic);
    assert_eq!(
        write(core, stream, &id(), &request)["error"]["code"],
        "conflict"
    );
    git(tree, &["reset", "--soft", head]);
    db.execute("UPDATE tasks SET head=?1 WHERE id=?2", params![head, task])
        .unwrap();
    db.execute(
        "UPDATE projects SET task_policy=json_set(task_policy,'$.target.branch','main') WHERE id=?1",
        [project],
    )
    .unwrap();
}

fn guarded_mail(
    core: &Core,
    db: &Connection,
    stream: &mut dyn IpcStream,
    legacy: &mut dyn IpcStream,
    args: &Value,
) {
    let role = id();
    let other = id();
    let assignment = id();
    for (role_id, key) in [(&role, "first"), (&other, "second")] {
        db.execute(
            "INSERT INTO roles (id,project_id,key,title,client,state,created_at,updated_at,seat)
             VALUES (?1,?2,?3,?3,'codex','never_started',1,1,'reviewer')",
            params![role_id, args["project_id"].as_str().unwrap(), key],
        )
        .unwrap();
    }
    let subject = json!({"kind":"commit","base":args["base"],"head":args["head"]});
    db.execute(
        "INSERT INTO task_assignments (id,task_id,role_id,purpose,attempt,by_actor,subject,started_at)
         VALUES (?1,?2,?3,'review',1,'{\"kind\":\"owner\"}',?4,1)",
        params![
            assignment,
            args["task_id"].as_str().unwrap(),
            role,
            subject.to_string()
        ],
    )
    .unwrap();
    let mut mail = json!({
        "project_id":args["project_id"],"task_id":args["task_id"],
        "to":{"kind":"role","role_id":role},"text":"added, new line 1",
        "expected_task":{"assignment_id":assignment,"base":args["base"],"head":args["head"]}
    });
    assert_eq!(
        write(core, legacy, &id(), &mail)["error"]["code"],
        "invalid_argument"
    );
    let mut missing = mail.clone();
    missing.as_object_mut().unwrap().remove("task_id");
    assert_eq!(
        write(core, stream, &id(), &missing)["error"]["code"],
        "invalid_argument"
    );
    let mut malformed = mail.clone();
    malformed["expected_task"]["path"] = json!("added");
    assert_eq!(
        write(core, stream, &id(), &malformed)["error"]["code"],
        "invalid_argument"
    );
    let mut wrong = mail.clone();
    wrong["to"]["role_id"] = json!(other);
    assert_eq!(
        write(core, stream, &id(), &wrong)["error"]["code"],
        "conflict"
    );
    for (key, value) in [
        ("assignment_id", json!(id())),
        ("base", args["head"].clone()),
        ("head", args["base"].clone()),
    ] {
        let mut stale = mail.clone();
        stale["expected_task"][key] = value;
        assert_eq!(
            write(core, stream, &id(), &stale)["error"]["code"],
            "conflict"
        );
    }
    let op = id();
    let sent = write(core, stream, &op, &mail);
    assert_eq!(sent["result"]["message"]["to"]["role_id"], role);
    db.execute(
        "UPDATE task_assignments SET subject=json_set(subject,'$.base',?1)",
        [args["head"].as_str().unwrap()],
    )
    .unwrap();
    assert_eq!(
        write(core, stream, &id(), &mail)["error"]["code"],
        "conflict"
    );
    db.execute("UPDATE task_assignments SET ended_at=2", [])
        .unwrap();
    assert_eq!(write(core, stream, &op, &mail)["result"], sent["result"]);
    assert_eq!(
        write(core, stream, &id(), &mail)["error"]["code"],
        "conflict"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM messages", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap(),
        1
    );
    mail.as_object_mut().unwrap().remove("expected_task");
    assert_eq!(
        write(core, legacy, &id(), &mail)["result"]["message"]["to"]["role_id"],
        role
    );
}
