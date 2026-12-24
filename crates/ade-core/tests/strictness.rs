//! The step that counts for a task, at the core's own calls (strictness.md 2 and 3). Git is real;
//! only process supervision and the local IPC transport are simulated by the platform fixture.
mod service_helpers;

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

use ade_platform::{IpcStream, fake::FakeConfig};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use service_helpers::{Core, hello};
use uuid::Uuid;

const CHOSEN_AT: &str = "2026-01-02T03:04:05.000Z";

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
            "-c",
            "core.autocrlf=false",
        ]);
    git
}

fn git(root: &Path, args: &[&str]) -> String {
    let output = command(root).args(args).output().unwrap();
    assert!(output.status.success(), "fixture command {}", args[0]);
    String::from_utf8(output.stdout).unwrap().trim().into()
}

/// A project whose task `topic` waits to be merged into `main`, without a review.
struct Shop {
    core: Core,
    stream: Box<dyn IpcStream>,
    db: Connection,
    project: String,
    worktree: String,
    head: String,
}

impl Shop {
    fn run(test: impl FnOnce(&mut Self)) {
        let scratch = tempfile::tempdir().unwrap();
        let (platform, machine) =
            ade_platform::fake::platform(FakeConfig::new(scratch.path())).unwrap();
        let repo = scratch.path().join("shop");
        let tree = scratch.path().join("topic");
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-b", "main"]);
        fs::write(repo.join("prices"), "1\n").unwrap();
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "initial"]);
        git(&repo, &["branch", "try"]);
        git(&repo, &["worktree", "add", "-b", "topic", "../topic"]);
        fs::write(tree.join("prices"), "2\n").unwrap();
        git(&tree, &["commit", "-am", "change"]);
        let head = git(&tree, &["rev-parse", "HEAD"]);

        let program = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .find(|dir| dir.is_absolute())
            .unwrap()
            .join("git");
        // The runner's environment is known here, but not its folder. Both checkouts share the
        // common directory, so either answers for the refs.
        let checkout = tree.clone();
        machine.register_program(
            program,
            Arc::new(move |ctx, args| {
                let env = ctx.environment();
                let cwd = env
                    .get(OsStr::new("GIT_DIR"))
                    .map_or(checkout.as_path(), Path::new);
                let output = command(cwd).args(&args).envs(env.iter()).output().unwrap();
                let _ = ctx.write_out(&output.stdout);
                ctx.exit(output.status.code().unwrap_or(1) as u32);
            }),
        );
        let core = Core::start(platform, machine.another_instance());
        let mut plain = core.connect();
        core.greet(&mut *plain);
        core.wait_initialized(&mut *plain);
        drop(plain);
        let mut stream = core.connect();
        let mut greeting = hello();
        greeting["features"] = json!(["agents", "tasks"]);
        core.write(&mut *stream, &greeting);
        assert_eq!(core.read(&mut *stream)["t"], "welcome");

        let db = Connection::open(core.client.paths.dirs().state.join("ade.sqlite3")).unwrap();
        let mut shop = Self {
            core,
            stream,
            db,
            project: Uuid::now_v7().to_string(),
            worktree: Uuid::now_v7().to_string(),
            head,
        };
        shop.seed(&repo, &tree);
        test(&mut shop);
        let Self {
            mut core,
            mut stream,
            db,
            ..
        } = shop;
        drop(db);
        core.stop(&mut *stream);
    }

    fn seed(&self, repo: &Path, tree: &Path) {
        let paths = &self.core.client.paths;
        let place = |path: PathBuf| {
            (
                paths.canonicalize(&path).unwrap().as_str().to_owned(),
                paths.file_id(&path).unwrap().as_str().to_owned(),
            )
        };
        let (path, file_id) = place(repo.to_owned());
        let (common, common_id) = place(repo.join(".git"));
        let policy = json!({
            "prefix":"SHOP","target":{"branch":"main","remote":null},"independence":"role",
            "max_review_rounds":3,"handin":{"pushed":false,"ci":{"mode":"none"}},
            "ci":{"mode":"none"},"refuse_attribution":false,"require_files_named":true
        });
        self.db
            .execute(
                "INSERT INTO projects (id,key,name,path,canonical_path,file_id,common_dir,
                     common_dir_file_id,state,added_at,updated_at,agent_mode,task_policy)
                 VALUES (?1,'shop','Shop',?2,?2,?3,?4,?5,'ok',1,1,'team',?6)",
                params![
                    self.project,
                    path,
                    file_id,
                    common,
                    common_id,
                    policy.to_string()
                ],
            )
            .unwrap();
        let (path, file_id) = place(tree.to_owned());
        let (admin, _) = place(repo.join(".git/worktrees/topic"));
        self.db
            .execute(
                "INSERT INTO worktrees (id,project_id,path,canonical_path,file_id,admin_dir,
                     location,origin,branch,state,created_at,updated_at)
                 VALUES (?1,?2,?3,?3,?4,?5,'sibling','ade','topic','ready',1,1)",
                params![self.worktree, self.project, path, file_id, admin],
            )
            .unwrap();
    }

    fn task(&self, key: &str) -> String {
        let id = Uuid::now_v7().to_string();
        self.db
            .execute(
                "INSERT INTO tasks (id,project_id,key,title,kind,state,last_step,created_by,
                     created_at,opened_at,updated_at,worktree_id,branch,head)
                 VALUES (?1,?2,?3,'Change the price','implementation','open','pm',
                     '{\"kind\":\"owner\"}',1,1,1,?4,'topic',?5)",
                params![id, self.project, key, self.worktree, self.head],
            )
            .unwrap();
        id
    }

    /// A worker whose terminal runs in the worktree of the tasks.
    fn builder(&self, key: &str) -> String {
        let role = Uuid::now_v7().to_string();
        self.db
            .execute(
                "INSERT INTO roles (id,project_id,key,title,client,state,created_at,updated_at,seat)
                 VALUES (?1,?2,?3,'Builder','codex','running',1,1,'worker')",
                params![role, self.project, key],
            )
            .unwrap();
        self.db
            .execute(
                "INSERT INTO terminals (id,project_id,cwd,cwd_canonical,shell_program,shell_args,
                     env_names,cols,rows,state,generation,position,created_at,updated_at,role_id,
                     worktree_id)
                 SELECT ?1,id,path,canonical_path,'fake','[]','[]',100,30,'running',1,1,1,1,?2,?3
                 FROM projects",
                params![Uuid::now_v7().to_string(), role, self.worktree],
            )
            .unwrap();
        role
    }

    fn strictness(step: &str) -> String {
        json!({"step":step,"by":{"kind":"owner"},"at":CHOSEN_AT}).to_string()
    }

    fn project_step(&self, step: Option<&str>) {
        self.db
            .execute(
                "UPDATE projects SET strictness = ?1",
                [step.map(Self::strictness)],
            )
            .unwrap();
    }

    fn branch_step(&self, branch: &str, step: Option<&str>) {
        self.db
            .execute("DELETE FROM branch_strictness WHERE branch = ?1", [branch])
            .unwrap();
        if let Some(step) = step {
            self.db
                .execute(
                    "INSERT INTO branch_strictness VALUES (?1, ?2, ?3)",
                    params![self.project, branch, Self::strictness(step)],
                )
                .unwrap();
        }
    }

    /// Goes on over a new connection, and gives the features the core agreed to.
    fn reconnect(&mut self, features: &[&str]) -> Value {
        self.stream = self.core.connect();
        let mut greeting = hello();
        greeting["features"] = json!(features);
        self.core.write(&mut *self.stream, &greeting);
        self.core.read(&mut *self.stream)["features"].clone()
    }

    fn send(&mut self, op: &str, args: Value) -> Value {
        let mut request = json!({"t":"req","id":7,"op":op,"args":args});
        if !matches!(
            op,
            "merge.check" | "strictness.get" | "task.get" | "task.list"
        ) {
            request["op_id"] = json!(Uuid::now_v7());
        }
        self.core.write(&mut *self.stream, &request);
        self.core.read(&mut *self.stream)
    }

    fn call(&mut self, op: &str, args: Value) -> Value {
        let response = self.send(op, args);
        assert_eq!(response["ok"], true, "{response}");
        response["result"].clone()
    }

    /// The items that do not pass, with their reasons, and the member of the one task.
    fn check(&mut self, task: &str) -> (Vec<(String, String)>, Value) {
        let check = self.call(
            "merge.check",
            json!({"project_id":self.project,"task_ids":[task]}),
        )["check"]
            .clone();
        let member = check["members"][0].clone();
        let failed: Vec<_> = check["items"]
            .as_array()
            .unwrap()
            .iter()
            .chain(member["items"].as_array().unwrap())
            .filter(|item| !matches!(item["state"].as_str(), Some("pass" | "not_required")))
            .map(|item| {
                (
                    item["name"].as_str().unwrap().to_owned(),
                    item["reason"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        assert_eq!(check["ready"], failed.is_empty(), "{check}");
        (failed, member)
    }
}

fn refused(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items
        .iter()
        .map(|(name, reason)| ((*name).to_owned(), (*reason).to_owned()))
        .collect()
}

#[test]
fn a_merge_asks_each_task_for_what_its_step_asks() {
    Shop::run(|shop| {
        let task = shop.task("SHOP-1");
        let unreviewed = refused(&[("review_approved", "none"), ("files_named", "unnamed")]);
        let (failed, before) = shop.check(&task);
        assert_eq!(failed, unreviewed);
        assert_eq!(before.get("strictness"), None);

        // Only the step of the branch it is merged into counts, not that of its own branch.
        shop.branch_step("topic", Some("draft"));
        assert_eq!(shop.check(&task), (unreviewed.clone(), before.clone()));

        shop.branch_step("main", Some("draft"));
        let (failed, member) = shop.check(&task);
        assert!(failed.is_empty(), "{failed:?}");
        assert_eq!(member["items"][5]["name"], "files_named");
        assert_eq!(member["items"][5]["state"], "not_required");
        assert_eq!(
            member["strictness"],
            json!({
                "step":"draft","source":"branch",
                "values":{"tests":"none","review":"none","rounds":1,"care":"go","ci":"skip"},
                "by":{"kind":"owner"},"at":CHOSEN_AT
            })
        );

        shop.branch_step("main", Some("fast"));
        let (failed, member) = shop.check(&task);
        assert_eq!(failed, unreviewed);
        assert_eq!(member["strictness"]["step"], "fast");

        // Without the step the policy set by hand holds again.
        shop.branch_step("main", None);
        assert_eq!(shop.check(&task), (unreviewed, before));
    });
}

#[test]
fn the_page_of_a_task_shows_its_step_and_the_rounds_it_gives() {
    Shop::run(|shop| {
        let parent = shop.task("SHOP-1");
        let task = shop.task("SHOP-2");
        shop.db
            .execute(
                "UPDATE tasks SET parent_id = ?1 WHERE id = ?2",
                params![parent, task],
            )
            .unwrap();
        let read = |shop: &mut Shop, id: &str| {
            let detail = shop.call("task.get", json!({"task":{"task_id":id}}))["task"].clone();
            let list = shop.call("task.list", json!({"project_id":shop.project}))["tasks"].clone();
            let row = list
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["id"] == id)
                .unwrap()
                .clone();
            for member in ["strictness", "target"] {
                assert_eq!(row.get(member), detail.get(member), "{member}");
            }
            (detail["max_review_rounds"].clone(), row)
        };
        let (rounds, row) = read(shop, &task);
        assert_eq!(rounds, 3);
        assert_eq!((row.get("strictness"), row.get("target")), (None, None));

        shop.project_step(Some("usual"));
        let (rounds, row) = read(shop, &task);
        assert_eq!(rounds, 2);
        assert_eq!(row["strictness"]["step"], "usual");
        assert_eq!(row["strictness"]["source"], "project");

        // The parent goes to `try` and takes its part along.
        shop.branch_step("try", Some("fast"));
        shop.db
            .execute(
                "UPDATE tasks SET target = '{\"branch\":\"try\",\"remote\":null}' WHERE id = ?1",
                [&parent],
            )
            .unwrap();
        let (rounds, row) = read(shop, &task);
        assert_eq!(rounds, 1);
        assert_eq!(row["target"], json!({"branch":"try","remote":null}));
        assert_eq!(row["strictness"]["step"], "fast");
        assert_eq!(row["strictness"]["source"], "branch");

        // A limit the task has of its own stays above the step's.
        shop.db
            .execute(
                "UPDATE tasks SET max_review_rounds = 5 WHERE id = ?1",
                [&task],
            )
            .unwrap();
        assert_eq!(read(shop, &task).0, 5);
    });
}

/// A later look at a deletion finds the choice it rested on.
#[test]
fn an_assignment_keeps_the_step_it_was_given_out_under() {
    Shop::run(|shop| {
        for (key, step) in [("SHOP-1", None), ("SHOP-2", Some("draft"))] {
            let task = shop.task(key);
            let role = shop.builder(&key.to_lowercase());
            shop.branch_step("main", step);
            shop.call(
                "task.dispatch",
                json!({"task_id":task,"to":{"kind":"role","role_id":role},"purpose":"work"}),
            );
            // The choice changes later, the assignment's copy does not.
            shop.branch_step("main", Some("careful"));
            let kept: Option<String> = shop
                .db
                .query_row(
                    "SELECT strictness FROM task_assignments WHERE task_id = ?1",
                    [&task],
                    |row| row.get(0),
                )
                .unwrap();
            let kept = kept.map(|text| serde_json::from_str::<Value>(&text).unwrap());
            let expected = step.map(|step| {
                json!({
                    "step":step,"source":"branch",
                    "values":{"tests":"none","review":"none","rounds":1,"care":"go","ci":"skip"},
                    "by":{"kind":"owner"},"at":CHOSEN_AT
                })
            });
            assert_eq!(kept, expected);
        }
    });
}

#[test]
fn a_client_sees_and_sets_the_steps_once_it_names_them() {
    Shop::run(|shop| {
        let project = shop.project.clone();
        let get = json!({"project_id":project});
        let set = json!({"project_id":project,"branch":"try","step":"fast"});
        let create = json!({
            "project_id":project,"title":"Banner","kind":"routine","target":"try"
        });
        for (op, args) in [("strictness.get", &get), ("strictness.set", &set)] {
            let refused = shop.send(op, args.clone());
            assert_eq!(refused["error"]["code"], "unknown_op", "{refused}");
        }
        let refused = shop.send("task.create", create.clone());
        assert_eq!(refused["error"]["code"], "invalid_argument");
        assert_eq!(refused["error"]["details"]["pointer"], "/args/target");

        assert_eq!(shop.reconnect(&["agents", "strictness"]), json!(["agents"]));
        let features = ["agents", "tasks", "strictness"];
        assert_eq!(shop.reconnect(&features), json!(features));
        let set = shop.call("strictness.set", set);
        assert_eq!(set["strictness"]["step"], "fast");
        let held = shop.call("strictness.get", get);
        assert_eq!(held["places"][0]["branch"], "try");
        let task = shop.call("task.create", create)["task"].clone();
        assert_eq!(task["target"], json!({"branch":"try","remote":null}));
        assert_eq!(task["strictness"]["step"], "fast");
    });
}
