//! A task whose PM and lead were all removed, and the PM who comes after them (tasks.md 2.2).

use super::*;
use crate::tasks::{TaskFault, caller_holder};

struct Team<'a> {
    core: &'a Core,
    db: Connection,
    project: String,
    _owner: Client,
}

impl<'a> Team<'a> {
    /// A project with no role yet.
    async fn new(core: &'a Core) -> Self {
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        Self {
            core,
            db: Connection::open(core.database()).unwrap(),
            project,
            _owner: owner,
        }
    }

    fn role(&self, key: &str, seat: &str) -> Caller {
        running_role(&self.db, &self.project, key, seat)
    }

    /// One request of `caller` through its grants. The owner's grants are those of the window.
    fn call(&self, caller: &Caller, op: &str, args: Value) -> Result<Value, TaskFault> {
        let principal = mail::principal(self.core, caller);
        let mut message = json!({"t":"req","id":1,"op":op,"args":args});
        if !matches!(op, "task.get" | "review.resolve") {
            message["op_id"] = json!(Uuid::now_v7());
        }
        let answer = if matches!(caller, Caller::Owner) {
            self.core
                .service
                .dispatch_task_as(caller, &principal, message)
        } else {
            self.core
                .service
                .dispatch_granted_as(caller, &principal, message)
        };
        answer.map(Value::Object)
    }

    /// A task that `by` creates, as its id and key.
    fn create(&self, by: &Caller) -> (String, String) {
        let args = json!({"project_id":self.project,"kind":"research","title":"Search"});
        let created = self.call(by, "task.create", args).unwrap();
        let word = |name: &str| created["task"][name].as_str().unwrap().to_owned();
        (word("id"), word("key"))
    }

    fn give(&self, by: &Caller, to: &Caller, task: &str, purpose: &str) -> Value {
        let args = json!({"task_id":task,"to":caller_holder(to),"purpose":purpose});
        self.call(by, "task.dispatch", args).unwrap()
    }

    fn hand_in(&self, by: &Caller, task: &str) -> Value {
        let args = json!({"task_id":task,"result":"ready","summary":"Done","report":"Report"});
        self.call(by, "task.return", args).unwrap()
    }

    fn task(&self, task: &str) -> Value {
        let args = json!({"task":{"task_id":task}});
        self.call(&Caller::Owner, "task.get", args).unwrap()["task"].take()
    }

    fn remove(&self, role: &Caller) {
        let store = self.core.service.store_handle().unwrap();
        store
            .lock()
            .unwrap()
            .apply(&[Change::RemoveRole {
                role: role_id(role),
                by: None,
                at: now(),
            }])
            .unwrap();
    }

    fn rows(&self) -> [i64; 3] {
        ["task_events", "messages", "task_assignments"].map(|table| {
            self.db
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap()
        })
    }

    fn journal(&self, task: &str) -> Vec<(String, Value)> {
        self.db
            .prepare("SELECT kind, data FROM task_events WHERE task_id = ?1 ORDER BY n")
            .unwrap()
            .query_map([task], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .unwrap()
            .map(|row| {
                let (kind, data) = row.unwrap();
                (kind, serde_json::from_str(&data).unwrap())
            })
            .collect()
    }

    /// The journal says who took the task over and from whom, right before what they did.
    fn assert_taken_over(&self, task: &str, from: &Caller, to: &Caller, then: &str) {
        let journal = self.journal(task);
        let at = journal
            .iter()
            .position(|(kind, data)| kind == "reassigned" && data["cause"] == "no_planner")
            .unwrap_or_else(|| panic!("nobody took the task over: {journal:?}"));
        assert_eq!(journal[at].1["from"], json!(caller_holder(from)));
        assert_eq!(journal[at].1["to"], json!(caller_holder(to)));
        assert_eq!(
            journal.get(at + 1).map(|(kind, _)| kind.as_str()),
            Some(then),
            "{journal:?}"
        );
    }

    /// The call is refused as outside the caller's tasks and writes nothing.
    fn refused(&self, by: &Caller, op: &str, args: Value) {
        let before = self.rows();
        let error = self.call(by, op, args).expect_err(op);
        assert_eq!(error.code, ErrorCode::PermissionDenied, "{op}: {error:?}");
        assert_eq!(error.details["reason"], "outside_scope", "{op}: {error:?}");
        assert_eq!(self.rows(), before, "{op}");
    }

    /// Nothing a PM could take the task with is open to `by`.
    fn refuses_all(&self, by: &Caller, to: &Caller, task: &str) {
        let holder = self.task(task)["holder"].clone();
        for (op, args) in [
            ("task.close", json!({"task_id":task,"outcome":"abandoned"})),
            (
                "task.dispatch",
                json!({"task_id":task,"to":caller_holder(to),"purpose":"work"}),
            ),
            ("task.update", json!({"task_id":task,"title":"Mine"})),
            ("task.reopen", json!({"task_id":task,"why":"Mine"})),
            (
                "task.reassign",
                json!({"project_id":self.project,"from":caller_holder(by),
                    "to":caller_holder(to),"task_ids":[task]}),
            ),
        ] {
            self.refused(by, op, args);
        }
        assert_eq!(self.task(task)["holder"], holder);
    }
}

fn role_id(caller: &Caller) -> &str {
    let Caller::Role { role_id, .. } = caller else {
        unreachable!("a role")
    };
    role_id
}

#[test]
fn a_new_pm_closes_and_dispatches_tasks_whose_planners_were_removed() {
    run(async {
        let core = Core::start();
        let team = Team::new(&core).await;
        let old_pm = team.role("planner", "pm");
        let lead = team.role("developer", "lead");
        let worker = team.role("builder", "worker");
        let second = team.role("helper", "worker");
        let (finished, _) = team.create(&old_pm);
        team.give(&old_pm, &lead, &finished, "lead");
        team.give(&lead, &worker, &finished, "work");
        team.hand_in(&worker, &finished);
        let (unfinished, _) = team.create(&old_pm);
        team.give(&old_pm, &lead, &unfinished, "lead");
        let new_pm = team.role("successor", "pm");
        let close = json!({"task_id":finished,"outcome":"merged"});
        let dispatch = json!({"task_id":unfinished,"to":caller_holder(&second),"purpose":"work"});

        // While the old planners are there, nothing changes.
        team.refused(&new_pm, "task.close", close.clone());
        team.refused(&new_pm, "task.dispatch", dispatch.clone());

        team.remove(&old_pm);
        team.remove(&lead);
        let error = team.call(&second, "task.close", close.clone()).unwrap_err();
        assert_eq!(error.details["reason"], "not_in_set");

        let closed = team.call(&new_pm, "task.close", close).unwrap();
        assert_eq!(closed["task"]["status"], "closed");
        assert_eq!(
            team.task(&finished)["close"]["by"]["role_id"],
            role_id(&new_pm)
        );
        team.assert_taken_over(&finished, &lead, &new_pm, "closed");

        let given = team.call(&new_pm, "task.dispatch", dispatch).unwrap();
        assert_eq!(
            given["task"]["holder"]["holder"],
            json!(caller_holder(&second))
        );
        let above: (String, String) = team
            .db
            .query_row(
                "SELECT p.role_id, p.purpose FROM task_assignments a
                 JOIN task_assignments p ON p.id = a.parent_id WHERE a.id = ?1",
                [given["assignment_id"].as_str().unwrap()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(above, (role_id(&new_pm).to_owned(), "plan".to_owned()));
        team.assert_taken_over(&unfinished, &lead, &new_pm, "dispatched");
    });
}

#[test]
fn a_refusal_by_the_chain_names_the_holder_and_the_command() {
    run(async {
        let core = Core::start();
        let team = Team::new(&core).await;
        let old_pm = team.role("planner", "pm");
        let lead = team.role("developer", "lead");
        let other = team.role("reader", "lead");
        let new_pm = team.role("successor", "pm");
        let session = Caller::Cli {
            project_id: Some(team.project.clone()),
            seat: Some(ControlSet::Lead),
            session: Some("external".into()),
        };
        let says =
            |by: &Caller, task: &str, key: &str, holder: Option<&Caller>, message: String| {
                let before = team.rows();
                let close = json!({"task_id":task,"outcome":"abandoned"});
                let error = team.call(by, "task.close", close).unwrap_err();
                assert_eq!(error.code, ErrorCode::PermissionDenied);
                assert_eq!(error.message, message);
                assert_eq!(error.details["reason"], "outside_scope");
                assert_eq!(error.details["op"], "task.close");
                assert_eq!(error.details["task_key"], key);
                assert_eq!(
                    error.details.get("holder").cloned(),
                    holder.map(|holder| json!(caller_holder(holder)))
                );
                assert_eq!(team.rows(), before);
            };
        let ask = |key: &str, holder: &str| {
            format!(
                "{key} is held by {holder}, so nothing changed. Ask them: \
                 ade mail send --to {holder} --task {key} --text-file <file>"
            )
        };

        let (planned, key) = team.create(&old_pm);
        says(
            &new_pm,
            &planned,
            &key,
            Some(&old_pm),
            format!(
                "{key} is held by planner, so nothing changed. To move it to yourself: \
                 ade task reassign {key} --from planner --to successor"
            ),
        );
        says(&other, &planned, &key, Some(&old_pm), ask(&key, "planner"));
        let (led, led_key) = team.create(&lead);
        for by in [&new_pm, &other] {
            says(by, &led, &led_key, Some(&lead), ask(&led_key, "developer"));
        }
        let (outside, outside_key) = team.create(&session);
        says(
            &new_pm,
            &outside,
            &outside_key,
            Some(&session),
            ask(&outside_key, "session:external"),
        );

        team.remove(&old_pm);
        says(
            &other,
            &planned,
            &key,
            None,
            format!(
                "{key} has no PM or lead on it, and only a PM can take it over. Ask: \
                 ade mail send --to successor --task {key} --text-file <file>"
            ),
        );
        team.remove(&new_pm);
        says(
            &other,
            &planned,
            &key,
            None,
            format!("{key} has no PM or lead on it. Only the owner can act on it."),
        );
    });
}

/// The controls: what stays as it was before a PM could take a task over.
#[test]
fn a_new_pm_gains_nothing_where_no_planner_was_removed() {
    run(async {
        let core = Core::start();
        let team = Team::new(&core).await;
        let worker = team.role("builder", "worker");
        let second = team.role("helper", "worker");
        // With no PM or lead yet, the owner's tasks have none, and one goes to a worker.
        let (never, _) = team.create(&Caller::Owner);
        let (straight, _) = team.create(&Caller::Owner);
        team.give(&Caller::Owner, &worker, &straight, "work");
        let old_pm = team.role("planner", "pm");
        let lead = team.role("developer", "lead");
        let new_pm = team.role("successor", "pm");
        team.refuses_all(&new_pm, &second, &never);
        team.refuses_all(&new_pm, &second, &straight);
        team.hand_in(&worker, &straight);
        team.refuses_all(&new_pm, &second, &straight);

        let (held, _) = team.create(&old_pm);
        team.give(&old_pm, &lead, &held, "lead");
        let (returned, _) = team.create(&old_pm);
        team.give(&old_pm, &lead, &returned, "lead");
        let blocked = json!({"task_id":returned,"result":"blocked","summary":"Not mine"});
        team.call(&lead, "task.return", blocked).unwrap();
        // A planner whose agent has stopped still holds the task.
        team.db
            .execute(
                "UPDATE roles SET state = 'ended' WHERE id IN (?1, ?2)",
                params![role_id(&old_pm), role_id(&lead)],
            )
            .unwrap();
        team.refuses_all(&new_pm, &second, &held);
        team.refuses_all(&new_pm, &second, &returned);
        // One planner of the task is still a role.
        team.remove(&old_pm);
        team.refuses_all(&new_pm, &second, &held);
        team.refuses_all(&new_pm, &second, &returned);

        team.remove(&lead);
        let next_lead = team.role("next", "lead");
        let reader = team.role("reader", "reviewer");
        team.refuses_all(&next_lead, &second, &held);
        for by in [&worker, &reader] {
            let close = json!({"task_id":held,"outcome":"abandoned"});
            let error = team.call(by, "task.close", close).unwrap_err();
            assert_eq!(error.details["reason"], "not_in_set");
        }
        // Without a key named, a reassign takes over nothing.
        let all = json!({"project_id":team.project,"from":caller_holder(&new_pm),
            "to":caller_holder(&next_lead)});
        let moved = team.call(&new_pm, "task.reassign", all).unwrap();
        assert_eq!(moved["tasks"], json!([]));
        // What the owner gives to a worker afterwards is the owner's.
        team.give(&Caller::Owner, &second, &held, "work");
        team.refuses_all(&new_pm, &worker, &held);
    });
}

#[test]
fn the_take_over_follows_the_rest_of_the_row() {
    run(async {
        let core = Core::start();
        let team = Team::new(&core).await;
        let old_pm = team.role("planner", "pm");
        let lead = team.role("developer", "lead");
        let worker = team.role("builder", "worker");
        let reviewer = team.role("reader", "reviewer");
        let (reviewed, _) = team.create(&old_pm);
        team.give(&old_pm, &lead, &reviewed, "lead");
        team.give(&lead, &worker, &reviewed, "work");
        let report = team.hand_in(&worker, &reviewed)["task"]["report_id"].clone();
        team.give(&lead, &reviewer, &reviewed, "review");
        let verdict = json!({"task_id":reviewed,"of":{"kind":"report","report_id":report},
            "verdict":"changes","report":"Review",
            "findings":[{"severity":"blocking","trigger":"observed","text":"Count"}]});
        team.call(&reviewer, "review.submit", verdict).unwrap();
        let (edited, _) = team.create(&old_pm);
        let (handed, _) = team.create(&old_pm);
        let (shut, _) = team.create(&old_pm);
        team.remove(&old_pm);
        team.remove(&lead);
        let abandon = json!({"task_id":shut,"outcome":"abandoned"});
        team.call(&Caller::Owner, "task.close", abandon).unwrap();
        let new_pm = team.role("successor", "pm");
        let next_lead = team.role("next", "lead");

        let title = json!({"task_id":edited,"title":"Kept"});
        let updated = team.call(&new_pm, "task.update", title).unwrap();
        assert_eq!(
            updated["task"]["holder"]["holder"],
            json!(caller_holder(&new_pm))
        );
        team.assert_taken_over(&edited, &old_pm, &new_pm, "updated");

        let hand = json!({"project_id":team.project,"from":caller_holder(&new_pm),
            "to":caller_holder(&next_lead),"task_ids":[handed]});
        let moved = team.call(&new_pm, "task.reassign", hand).unwrap();
        assert_eq!(
            moved["tasks"][0]["holder"]["holder"],
            json!(caller_holder(&next_lead))
        );
        assert_eq!(moved["tasks"][0]["holder"]["purpose"], "lead");
        let journal = team.journal(&handed);
        let (kind, data) = journal.last().unwrap();
        assert_eq!(kind, "reassigned");
        assert_eq!(data["cause"], "no_planner");
        assert_eq!(data["from"], json!(caller_holder(&old_pm)));
        assert_eq!(data["to"], json!(caller_holder(&next_lead)));

        let again = json!({"task_id":shut,"why":"Once more"});
        let reopened = team.call(&new_pm, "task.reopen", again).unwrap();
        assert_eq!(
            reopened["task"]["holder"]["holder"],
            json!(caller_holder(&new_pm))
        );
        team.assert_taken_over(&shut, &old_pm, &new_pm, "reopened");

        let dropped = json!({"task_id":reviewed,"finding":"F1.1","action":"dropped",
            "ref":"Not needed"});
        let resolved = team.call(&new_pm, "review.resolve", dropped).unwrap();
        assert_eq!(
            resolved["task"]["holder"]["holder"],
            json!(caller_holder(&new_pm))
        );
        team.assert_taken_over(&reviewed, &lead, &new_pm, "finding_resolved");
    });
}

fn git_in(root: &Path, args: &[String]) -> std::process::Output {
    std::process::Command::new("git")
        .args(args)
        .current_dir(root.join("shop"))
        .env("GIT_CONFIG_GLOBAL", root.join("global.gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap()
}

/// Real Git in the project's folder, with `topic` one commit above `main` and checked out in the
/// worktree of `worker`. Returns that commit.
fn branch_to_merge(team: &Team<'_>, worker: &Caller) -> String {
    let root = team.core.root.path().canonicalize().unwrap();
    let folder = root.clone();
    team.core.machine.register_program(
        root.join("git-fixture"),
        Arc::new(move |ctx: ProcCtx, args| {
            let output = git_in(&folder, &args);
            ctx.write_out(&output.stdout).unwrap();
            ctx.exit(u32::try_from(output.status.code().unwrap_or(128)).unwrap());
        }),
    );
    let git = |args: &[&str]| {
        let args: Vec<String> = args.iter().map(|&arg| arg.into()).collect();
        let output = git_in(&root, &args);
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let commit = |file: &str| {
        std::fs::write(root.join("shop").join(file), "text\n").unwrap();
        git(&["add", "--", file]);
        git(&["commit", "-m", file]);
    };
    git(&["init", "--initial-branch=main"]);
    git(&["config", "user.name", "ADE takeover fixture"]);
    git(&["config", "user.email", "fixture@example.invalid"]);
    commit("base.txt");
    git(&["switch", "-c", "topic"]);
    commit("feature.txt");

    let tree = Uuid::now_v7().to_string();
    team.db
        .execute(
            "INSERT INTO worktrees (id, project_id, path, canonical_path, file_id, location,
                origin, branch, state, created_at, updated_at)
             SELECT ?1, id, path, canonical_path, file_id, 'sibling', 'ade', 'topic', 'ready', 1, 1
             FROM projects WHERE id = ?2",
            params![tree, team.project],
        )
        .unwrap();
    let Caller::Role { terminal_id, .. } = worker else {
        unreachable!("a role")
    };
    team.db
        .execute(
            "UPDATE terminals SET worktree_id = ?1 WHERE id = ?2",
            params![tree, terminal_id],
        )
        .unwrap();
    git(&["rev-parse", "HEAD"])
}

#[test]
fn a_new_pm_approves_the_merge_of_a_task_whose_planners_were_removed() {
    run(async {
        let core = Core::start_with_ci(true);
        let team = Team::new(&core).await;
        let old_pm = team.role("planner", "pm");
        let lead = team.role("developer", "lead");
        let worker = team.role("builder", "worker");
        let reviewer = team.role("reader", "reviewer");
        let head = branch_to_merge(&team, &worker);
        let args = json!({"project_id":team.project,"kind":"implementation","title":"Feature"});
        let created = team.call(&old_pm, "task.create", args).unwrap();
        let task = created["task"]["id"].as_str().unwrap().to_owned();
        team.db
            .execute(
                "UPDATE projects SET task_policy = json_set(task_policy, '$.ci', json(?2))
                 WHERE id = ?1",
                params![team.project, json!({"mode":"none"}).to_string()],
            )
            .unwrap();
        team.give(&old_pm, &lead, &task, "lead");
        team.give(&lead, &worker, &task, "work");
        let ready = json!({"task_id":task,"result":"ready","summary":"Done","head":head});
        team.call(&worker, "task.return", ready).unwrap();
        team.give(&lead, &reviewer, &task, "review");
        let verdict = json!({"task_id":task,"of":{"kind":"commit","head":head},
            "verdict":"approve","findings":[],"report":"Read feature.txt"});
        team.call(&reviewer, "review.submit", verdict).unwrap();
        let new_pm = team.role("successor", "pm");
        let approve = json!({"project_id":team.project,"integration_head":head,
            "members":[{"task_id":task,"head":head}]});

        team.refused(&new_pm, "merge.approve", approve.clone());

        team.remove(&old_pm);
        team.remove(&lead);
        let approved = team.call(&new_pm, "merge.approve", approve).unwrap();
        assert_eq!(
            approved["receipt"]["approved_by"]["role_id"],
            role_id(&new_pm)
        );
        assert_eq!(
            team.task(&task)["holder"]["holder"],
            json!(caller_holder(&new_pm))
        );
        team.assert_taken_over(&task, &lead, &new_pm, "merge_approved");
    });
}
