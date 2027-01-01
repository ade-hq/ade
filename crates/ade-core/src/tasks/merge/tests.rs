use std::{
    process::{Command, Output},
    sync::Mutex,
};

use super::*;
use crate::wire::{common::Principal, tasks::TaskHolder};

mod no_checks_tests;
mod opening;
mod review_parts;
#[path = "tests/task_step.rs"]
mod task_step;

const ORIGIN: &str = "https://github.com/ade-hq/ade.git";

struct Repo {
    core: Core,
    path: PathBuf,
    db: Connection,
    project: String,
    principal: Principal,
    pm: Caller,
    worker: Caller,
    reviewer: Caller,
    base: String,
    jobs: Arc<Mutex<Option<Vec<Value>>>>,
}

impl Repo {
    async fn new() -> Self {
        Self::with_git_pause(None).await
    }

    async fn with_git_pause(pause: Option<Arc<opening::GitPause>>) -> Self {
        let core = Core::start_with_ci(true);
        let root = core.root.path().canonicalize().unwrap();
        let path = root.join("shop");
        let config = root.join("global.gitconfig");
        let fixture_path = path.clone();
        let fixture_config = config.clone();
        core.machine.register_program(
            root.join("git-fixture"),
            Arc::new(move |ctx: ProcCtx, args| {
                if let Some(pause) = &pause
                    && args.iter().any(|arg| arg == "ls-remote")
                {
                    pause.wait();
                }
                if args.ends_with(&["remote".into(), "get-url".into(), "origin".into()]) {
                    ctx.write_out(format!("{ORIGIN}\n").as_bytes()).unwrap();
                    ctx.exit(0);
                    return;
                }
                let output = git_command(&fixture_path, &fixture_config, &args);
                ctx.write_out(&output.stdout).unwrap();
                ctx.exit(u32::try_from(output.status.code().unwrap_or(128)).unwrap());
            }),
        );
        let jobs = Arc::new(Mutex::new(Some(Vec::<Value>::new())));
        let answers = jobs.clone();
        core.machine.register_program(
            root.join("gh"),
            Arc::new(move |ctx: ProcCtx, args| {
                if args.first().is_some_and(|arg| arg == "auth") {
                    ctx.write_out(b"fixture-only\n").unwrap();
                    ctx.exit(0);
                    return;
                }
                let endpoint = args.iter().find(|arg| arg.starts_with("repos/"));
                let reading = answers.lock().unwrap();
                let response = endpoint.zip(reading.as_ref()).and_then(|(endpoint, rows)| {
                    if endpoint.contains("/check-runs?") {
                        let head = endpoint.split('/').nth(4)?;
                        let checks = rows
                            .iter()
                            .filter(|row| row["query_head"] == head)
                            .map(|row| row["check"].clone())
                            .collect::<Vec<_>>();
                        Some(json!([{"check_runs":checks}]))
                    } else {
                        rows.iter().find_map(|row| {
                            let (kind, value) = if endpoint.contains("/actions/jobs/") {
                                ("jobs", &row["job"])
                            } else {
                                ("runs", &row["run"])
                            };
                            endpoint
                                .ends_with(&format!("/{kind}/{}", value["id"]))
                                .then(|| value.clone())
                        })
                    }
                });
                if let Some(response) = response {
                    ctx.write_out(response.to_string().as_bytes()).unwrap();
                    ctx.exit(0);
                } else {
                    ctx.exit(2);
                }
            }),
        );
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let principal = serde_json::from_value(owner.welcome["principal"].clone()).unwrap();
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &project, "planner", "pm");
        let worker = running_role(&db, &project, "builder", "worker");
        let reviewer = running_role(&db, &project, "reader", "reviewer");
        let tree = Uuid::now_v7().to_string();
        db.execute(
            "INSERT INTO worktrees (id, project_id, path, canonical_path, file_id, location,
                origin, branch, state, created_at, updated_at)
             SELECT ?1, id, path, canonical_path, file_id, 'sibling', 'ade', 'topic', 'ready', 1, 1
             FROM projects WHERE id = ?2",
            params![tree, project],
        )
        .unwrap();
        let Caller::Role { terminal_id, .. } = &worker else {
            unreachable!()
        };
        db.execute(
            "UPDATE terminals SET worktree_id = ?1 WHERE id = ?2",
            params![tree, terminal_id],
        )
        .unwrap();
        let mut repo = Self {
            core,
            path,
            db,
            project,
            principal,
            pm,
            worker,
            reviewer,
            base: String::new(),
            jobs,
        };
        repo.git(&["init", "--initial-branch=main"]);
        repo.git(&["config", "user.name", "ADE merge fixture"]);
        repo.git(&["config", "user.email", "fixture@example.invalid"]);
        repo.base = repo.commit("base.txt", "initial", "initial");
        repo.git(&["switch", "-c", "topic"]);
        repo.git(&["init", "--bare", "../remote.git"]);
        repo.git(&["config", "url.../remote.git.insteadOf", ORIGIN]);
        repo.git(&["remote", "add", "origin", ORIGIN]);
        repo.git(&["push", "origin", "main"]);
        repo
    }

    fn git(&self, args: &[&str]) -> String {
        let config = self.path.parent().unwrap().join("global.gitconfig");
        let output = git_command(&self.path, &config, args);
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().into()
    }

    fn commit(&self, path: &str, content: &str, message: &str) -> String {
        std::fs::write(self.path.join(path), format!("{content}\n")).unwrap();
        self.git(&["add", "--", path]);
        self.git(&["commit", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn call(
        &self,
        caller: &Caller,
        op: &str,
        args: Value,
    ) -> Result<JsonObject, crate::tasks::TaskFault> {
        let mut req = json!({"t":"req","id":1,"op":op,"args":args});
        if !matches!(op, "merge.check" | "task.get" | "task.events") && op != "review.resolve" {
            req["op_id"] = json!(Uuid::now_v7());
        }
        self.core
            .service
            .dispatch_task_as(caller, &self.principal, req)
    }

    fn task(&self, stacked: Option<&str>) -> (String, String) {
        let mut args =
            json!({"project_id":self.project,"kind":"implementation","title":"Merge fixture"});
        if let Some(stacked) = stacked {
            args["stacked_on"] = json!(stacked);
        }
        let result = self.call(&self.pm, "task.create", args).unwrap();
        let id = result["task"]["id"].as_str().unwrap().to_owned();
        self.call(
            &self.pm,
            "task.dispatch",
            json!({"task_id":id,"to":crate::tasks::caller_holder(&self.worker),"purpose":"work"}),
        )
        .unwrap();
        let head = self.git(&["rev-parse", "HEAD"]);
        self.call(
            &self.worker,
            "task.return",
            json!({"task_id":id,"result":"ready","summary":"Done","head":head}),
        )
        .unwrap();
        (id, head)
    }

    fn review(&self, id: &str, head: &str, verdict: &str, report: &str) -> String {
        self.call(&self.pm, "task.dispatch",
            json!({"task_id":id,"to":crate::tasks::caller_holder(&self.reviewer),"purpose":"review"})).unwrap();
        let findings = if verdict == "changes" {
            json!([{"severity":"blocking","trigger":"observed","text":"Fix the output"}])
        } else {
            json!([])
        };
        let result = self.call(&self.reviewer, "review.submit",
            json!({"task_id":id,"of":{"kind":"commit","head":head},"verdict":verdict,"findings":findings,"report":report})).unwrap();
        result["receipt_id"].as_str().unwrap().into()
    }

    fn policy(&self, path: &str, value: Value) {
        self.db.execute("UPDATE projects SET task_policy = json_set(task_policy, ?2, json(?3)) WHERE id = ?1",
            params![self.project, path, value.to_string()]).unwrap();
    }

    fn check(&self, ids: &[&str]) -> Value {
        self.call(
            &Caller::Owner,
            "merge.check",
            json!({"project_id":self.project,"task_ids":ids}),
        )
        .unwrap()["check"]
            .clone()
    }

    fn approve(&self, members: &[(&str, &str)]) -> Result<JsonObject, crate::tasks::TaskFault> {
        let head = members.last().unwrap().1;
        self.call(&self.pm, "merge.approve", json!({"project_id":self.project,"integration_head":head,
            "members": members.iter().map(|(id, head)| json!({"task_id":id,"head":head})).collect::<Vec<_>>() }))
    }

    fn record(
        &self,
        receipt: &Value,
        commit: &str,
        accept: bool,
    ) -> Result<JsonObject, crate::tasks::TaskFault> {
        self.call(
            &self.pm,
            "merge.record",
            json!({"project_id":self.project,"receipt_id":receipt,
            "commit":commit,"accept_unverified":accept}),
        )
    }

    fn detail(&self, id: &str) -> Value {
        self.call(&self.pm, "task.get", json!({"task":{"task_id":id}}))
            .unwrap()["task"]
            .clone()
    }

    fn no_ci(&self) {
        self.policy("$.ci", json!({"mode":"none"}));
    }

    fn ci(&self) {
        let interval = std::time::Duration::from_millis(10);
        self.core.service.ci.set_test_read_interval(interval);
        self.policy(
            "$.ci",
            json!({"mode":"required","required":[{"check":"gate",
            "workflow":".github/workflows/gate.yml","events":["push"],"refs":["main","full/*"],
            "runner":{"hosted":true,"labels":["ubuntu-24.04"]}}]}),
        );
    }

    fn move_target(&self, head: &str) {
        self.git(&["update-ref", "refs/heads/main", head]);
        self.git(&["push", "origin", "main"]);
    }
}

fn git_command(path: &Path, config: &Path, args: &[impl AsRef<std::ffi::OsStr>]) -> Output {
    Command::new("git")
        .args(args)
        .current_dir(path)
        .env("GIT_CONFIG_GLOBAL", config)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap()
}

fn failure(check: &Value, name: &str, reason: &str) {
    let items = check["items"].as_array().unwrap().iter().chain(
        check["members"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|m| m["items"].as_array().unwrap()),
    );
    let failed = items
        .filter(|item| matches!(item["state"].as_str(), Some("fail" | "pending")))
        .map(|item| (&item["name"], &item["reason"]))
        .collect::<Vec<_>>();
    assert_eq!(failed, vec![(&json!(name), &json!(reason))], "{check}");
    assert_eq!(check["ready"], false);
}

fn gate(head: &str, id: u64) -> Value {
    let template = include_str!("../../../tests/fixtures/ci_receipts/gate.json");
    let mut row: Value = serde_json::from_str(&template.replace(&"a".repeat(40), head)).unwrap();
    row["check"]["id"] = json!(id);
    row["job"]["id"] = json!(id);
    row["job"]["run_id"] = json!(id + 100);
    row["run"]["id"] = json!(id + 100);
    row["query_head"] = json!(head);
    row
}

#[test]
fn merge_checks_git_failures_in_isolation_and_records_a_moved_tip_once() {
    run(async {
        let repo = Repo::new().await;
        repo.commit("feature.txt", "work", "feature");
        let (id, head) = repo.task(None);
        repo.no_ci();
        failure(&repo.check(&[&id]), "review_approved", "none");
        repo.review(&id, &head, "approve", "Read feature.txt");
        let clean = repo.check(&[&id]);
        assert_eq!(clean["ready"], true);
        let again = repo.check(&[&id]);
        assert_eq!(clean["items"], again["items"]);
        assert_eq!(clean["members"], again["members"]);
        std::fs::write(repo.path.join("untracked.txt"), "unsaved").unwrap();
        failure(&repo.check(&[&id]), "worktree_clean", "dirty");
        std::fs::remove_file(repo.path.join("untracked.txt")).unwrap();

        repo.git(&["switch", "--detach", &head]);
        let moved = repo.commit("extra.txt", "later", "extra");
        repo.git(&["update-ref", "refs/heads/topic", &moved]);
        failure(&repo.check(&[&id]), "head_is_tip", "moved");
        failure(&repo.check(&[&id]), "head_is_tip", "moved");
        let events = repo
            .call(&repo.pm, "task.events", json!({"task_id":id}))
            .unwrap();
        assert_eq!(
            events["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|event| event["kind"] == "head_changed")
                .count(),
            1
        );
        repo.git(&["branch", "-D", "topic"]);
        failure(&repo.check(&[&id]), "head_is_tip", "no_branch");
        repo.git(&["branch", "topic", &head]);

        repo.policy("$.target.branch", json!("absent"));
        let unknown = repo.check(&[&id]);
        failure(&unknown, "base_contained", "target_unknown");
        assert_eq!(
            unknown["items"][0]["evidence"]["detail"],
            "Fetch the target branch and retry"
        );
        let refusal = repo.approve(&[(&id, &head)]).unwrap_err();
        assert_eq!(refusal.message, "Fetch the target branch and retry");
        repo.policy("$.target.branch", json!("main"));
        repo.git(&["switch", "main"]);
        let advanced = repo.commit("target.txt", "target advanced", "target advanced");
        repo.git(&["push", "origin", "main"]);
        repo.git(&["switch", "topic"]);
        failure(&repo.check(&[&id]), "base_contained", "behind");
        repo.git(&["rebase", &advanced]);
        let rebased = repo.git(&["rev-parse", "HEAD"]);
        repo.call(
            &repo.pm,
            "task.update",
            json!({"task_id":id,"head":rebased}),
        )
        .unwrap();
        let carried = repo.approve(&[(&id, &rebased)]).unwrap();
        assert_eq!(
            carried["receipt"]["members"][0]["covered_by"][0]["how"],
            "carried"
        );
        repo.move_target(&rebased);
        failure(&repo.check(&[&id]), "base_contained", "nothing_to_merge");
        assert_eq!(
            repo.record(&carried["receipt"]["id"], &rebased, false)
                .unwrap()["receipt"]["method"],
            "ff"
        );
        assert_eq!(repo.detail(&id)["close"]["accepted"]["by"], "review");
    });
}

#[test]
fn merge_checks_review_findings_files_and_attribution() {
    run(async {
        let repo = Repo::new().await;
        let head = repo.commit(
            "feature.txt",
            "work",
            "feature\n\nCo-authored-by: Person <person@example.invalid>",
        );
        let (id, _) = repo.task(None);
        repo.no_ci();
        repo.policy("$.max_review_rounds", json!(4));
        let changes = repo.review(&id, &head, "changes", "Read feature.txt");
        repo.call(&repo.pm, "review.resolve", json!({"task_id":id,"finding":"F1.1","action":"dropped","ref":"Follow-up was unnecessary"})).unwrap();
        failure(&repo.check(&[&id]), "review_approved", "changes");
        repo.call(
            &repo.pm,
            "review.verify_fix",
            json!({"task_id":id,"review_id":changes,
            "of":{"kind":"commit","head":head},"cause":"findings","report":"Verified"}),
        )
        .unwrap();

        repo.policy("$.refuse_attribution", json!(true));
        failure(&repo.check(&[&id]), "no_attribution", "found");
        repo.policy("$.refuse_attribution", json!(false));

        let review_id = repo.review(&id, &head, "changes", "Read feature.txt");
        repo.review(&id, &head, "approve", "Read feature.txt");
        failure(&repo.check(&[&id]), "findings_settled", "open");
        let finding_id: String = repo
            .db
            .query_row(
                "SELECT finding_id FROM finding_reports WHERE receipt_id = ?1",
                [review_id],
                |row| row.get(0),
            )
            .unwrap();
        repo.call(&repo.pm, "review.resolve", json!({"task_id":id,"finding":finding_id,"action":"dropped","ref":"Follow-up was unnecessary"})).unwrap();
        let detail = repo.detail(&id);
        let last = detail["reviews"].as_array().unwrap().last().unwrap();
        let review_id = last["id"].as_str().unwrap();

        repo.policy("$.require_files_named", json!(true));
        let report_id = last["report"]["report_id"].as_str().unwrap();
        repo.db
            .execute(
                "UPDATE task_reports SET text = 'Omitted' WHERE id = ?1",
                [report_id],
            )
            .unwrap();
        failure(&repo.check(&[&id]), "files_named", "unnamed");
        repo.policy("$.require_files_named", json!(false));
        repo.policy("$.independence", json!("vendor"));
        let original = json!(["anthropic"]);
        repo.db
            .execute(
                "UPDATE review_receipts SET vendors = '[\"unknown\"]' WHERE id = ?1",
                [review_id],
            )
            .unwrap();
        failure(&repo.check(&[&id]), "review_independent", "unknown_vendor");
        // Add the reviewer's maker to a historical author generation.
        repo.db
            .execute(
                "UPDATE assignment_generations SET vendors = ?1 WHERE assignment_id IN
            (SELECT id FROM task_assignments WHERE task_id = ?2 AND purpose = 'work')",
                params![original.to_string(), id],
            )
            .unwrap();
        repo.db
            .execute(
                "UPDATE review_receipts SET vendors = ?2 WHERE id = ?1",
                params![review_id, original.to_string()],
            )
            .unwrap();
        failure(&repo.check(&[&id]), "review_independent", "same_vendor");
        let role = crate::tasks::caller_holder(&repo.worker).unwrap();
        let TaskHolder::Role { role_id } = role else {
            unreachable!()
        };
        repo.db.execute("UPDATE review_receipts SET by_actor = json_set(by_actor, '$.role_id', ?2) WHERE id = ?1",
            params![review_id, role_id]).unwrap();
        failure(&repo.check(&[&id]), "review_independent", "same_role");

        repo.policy("$.independence", json!("role"));
        repo.db
            .execute(
                "UPDATE review_receipts SET by_actor = json(?2) WHERE id = ?1",
                params![review_id, last["by"].to_string()],
            )
            .unwrap();
        let fixed = repo.commit("feature.txt", "different content", "fix");
        repo.call(&repo.pm, "task.update", json!({"task_id":id,"head":fixed}))
            .unwrap();
        failure(&repo.check(&[&id]), "review_approved", "stale");
    });
}

#[test]
fn merge_uses_only_fresh_integration_ci_and_keeps_the_first_failed_attempt() {
    run(async {
        let repo = Repo::new().await;
        repo.commit("feature.txt", "work", "feature");
        let (id, head) = repo.task(None);
        repo.review(&id, &head, "approve", "Read feature.txt");
        repo.ci();
        failure(&repo.check(&[&id]), "ci_passed", "missing");
        let mut queued = gate(&head, 1);
        queued["check"]["status"] = json!("queued");
        queued["check"]["conclusion"] = Value::Null;
        *repo.jobs.lock().unwrap() = Some(vec![queued]);
        failure(&repo.check(&[&id]), "ci_passed", "running");

        let reasons = [
            ("/check/conclusion", json!("failure"), "conclusion"),
            ("/check/app/slug", json!("external"), "app"),
            ("/job/run_attempt", Value::Null, "malformed"),
            ("/run/head_sha", json!("b".repeat(40)), "run_head"),
            (
                "/run/head_repository/full_name",
                json!("example/fork"),
                "repository",
            ),
            (
                "/run/path",
                json!(".github/workflows/quick.yml"),
                "workflow",
            ),
            ("/run/event", json!("workflow_dispatch"), "event"),
            ("/run/head_branch", json!("topic"), "ref"),
            ("/job/runner_name", json!("private runner"), "runner"),
        ];
        let mut receipts = Vec::new();
        for (index, (pointer, value, reason)) in reasons.into_iter().enumerate() {
            let mut row = gate(&head, index as u64 + 2);
            *row.pointer_mut(pointer).unwrap() = value;
            receipts.push(row);
            *repo.jobs.lock().unwrap() = Some(receipts.clone());
            failure(&repo.check(&[&id]), "ci_passed", reason);
        }
        let mut passing = gate(&head, 20);
        passing["job"]["run_attempt"] = json!(2);
        passing["run"]["run_attempt"] = json!(2);
        receipts.push(passing);
        *repo.jobs.lock().unwrap() = Some(receipts);
        assert_eq!(repo.check(&[&id])["ready"], true);
        let old = repo.approve(&[(&id, &head)]).unwrap();
        *repo.jobs.lock().unwrap() = None;
        failure(&repo.check(&[&id]), "ci_passed", "unavailable");
        let denied = repo.approve(&[(&id, &head)]).unwrap_err();
        assert_eq!(denied.code, ErrorCode::MergeRefused);
        assert_eq!(
            denied.details["items"],
            json!([{"name":"ci_passed","task_id":null,"reason":"unavailable"}])
        );
        repo.move_target(&head);
        repo.record(&old["receipt"]["id"], &head, false).unwrap();
        let close = &repo.detail(&id)["close"];
        assert_eq!(close["first_gate"], "fail");
        assert_eq!(close["gate"]["result"], "pass");
        assert_eq!(close["gate"]["head"], head);
    });
}

#[test]
fn merge_stack_uses_the_last_head_and_closes_members_in_order() {
    run(async {
        let repo = Repo::new().await;
        let anchor = repo
            .call(
                &repo.pm,
                "task.create",
                json!({
                    "project_id":repo.project,"kind":"routine","title":"Done anchor",
                    "board":{"status":"done","position":2_147_483_647},
                }),
            )
            .unwrap();
        let anchor = anchor["task"]["id"].as_str().unwrap();
        repo.commit("first.txt", "first", "first");
        let (first, first_head) = repo.task(None);
        repo.review(&first, &first_head, "approve", "Read first.txt");
        repo.git(&["switch", "-c", "upper"]);
        repo.commit("second.txt", "second", "second");
        let (second, second_head) = repo.task(Some(&first));
        repo.review(&second, &second_head, "approve", "Read second.txt");
        *repo.jobs.lock().unwrap() = Some(vec![gate(&second_head, 1)]);
        repo.no_ci();
        failure(
            &repo.check(&[&second, &first]),
            "base_contained",
            "stack_order",
        );
        repo.ci();
        let approval = repo
            .approve(&[(&first, &first_head), (&second, &second_head)])
            .unwrap();
        let replacement = repo
            .approve(&[(&first, &first_head), (&second, &second_head)])
            .unwrap();
        let obsolete = repo
            .record(&approval["receipt"]["id"], &second_head, false)
            .unwrap_err();
        assert_eq!(obsolete.details["reason"], "changed");
        repo.git(&["switch", "main"]);
        repo.git(&["merge", "--squash", "upper"]);
        repo.git(&["commit", "-m", "Squash stack"]);
        let squash = repo.git(&["rev-parse", "HEAD"]);
        repo.git(&["push", "origin", "main"]);
        let refusal = repo
            .record(&replacement["receipt"]["id"], &squash, false)
            .unwrap_err();
        assert_eq!(refusal.details["reason"], "not_this_head");
        assert_eq!(repo.detail(&first)["state"], "open");
        assert_eq!(repo.detail(&second)["state"], "open");
        repo.git(&["switch", "upper"]);
        repo.git(&["update-ref", "refs/heads/main", &second_head]);
        repo.git(&["push", "--force-with-lease", "origin", "main"]);
        let result = repo
            .record(&replacement["receipt"]["id"], &second_head, false)
            .unwrap();
        assert_eq!(result["receipt"]["method"], "ff");
        assert_eq!(
            result["receipt"]["members"][0]["commits"],
            json!([first_head])
        );
        assert_eq!(
            result["receipt"]["members"][1]["commits"],
            json!([second_head])
        );
        assert_eq!(result["tasks"][0]["id"], first);
        assert_eq!(result["tasks"][1]["id"], second);
        assert_eq!(repo.detail(anchor)["board"]["position"], 0);
        assert_eq!(result["tasks"][0]["board"]["position"], 1024);
        assert_eq!(result["tasks"][1]["board"]["position"], 2048);
        for id in [&first, &second] {
            let detail = repo.detail(id);
            assert_eq!(detail["outcome"], "merged");
            assert_eq!(detail["board"]["status"], "done");
            assert_eq!(detail["close"]["gate"]["head"], second_head);
            assert_eq!(detail["close"]["first_gate"], "pass");
            let result = repo
                .call(&repo.pm, "task.events", json!({"task_id":id}))
                .unwrap();
            let closes = result["events"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|event| matches!(event["kind"].as_str(), Some("merged" | "closed")))
                .collect::<Vec<_>>();
            assert_eq!(closes.len(), 1);
            assert_eq!(closes[0]["kind"], "merged");
            assert_eq!(
                closes[0]["data"]["fields"],
                json!(["board.status", "board.position"])
            );
            assert_eq!(
                closes[0]["data"]["receipt_id"],
                replacement["receipt"]["id"]
            );
        }
    });
}

#[test]
fn merge_checks_the_upper_task_after_the_lower_merges_alone() {
    run(async {
        let repo = Repo::new().await;
        repo.commit("first.txt", "first", "first");
        let (first, first_head) = repo.task(None);
        repo.no_ci();
        repo.review(&first, &first_head, "approve", "Read first.txt");
        repo.git(&["switch", "-c", "upper"]);
        repo.commit("second.txt", "second", "second");
        let (second, second_head) = repo.task(Some(&first));
        repo.review(&second, &second_head, "approve", "Read second.txt");
        failure(&repo.check(&[&second]), "base_contained", "stack_order");

        let approval = repo.approve(&[(&first, &first_head)]).unwrap();
        repo.move_target(&first_head);
        repo.record(&approval["receipt"]["id"], &first_head, false)
            .unwrap();
        assert_eq!(repo.detail(&second)["stacked_on"], first);
        let check = repo.check(&[&second]);
        assert_eq!(check["ready"], true, "{check}");
        assert_eq!(check["members"][0]["subject"]["base"], first_head);
    });
}

#[test]
fn merge_records_merge_and_squash_checks_remote_membership_and_handles_unapproved_work() {
    run(async {
        for (method, approved) in [
            ("merge", true),
            ("squash", true),
            ("ff", false),
            ("merge", false),
            ("squash", false),
        ] {
            let repo = Repo::new().await;
            repo.commit("feature.txt", "one", "first commit");
            let second_commit = repo.commit("feature.txt", "two", "second commit");
            let (id, head) = repo.task(None);
            repo.no_ci();
            repo.review(&id, &head, "approve", "Read feature.txt");
            let approval = approved.then(|| repo.approve(&[(&id, &head)]).unwrap());
            let record = |commit: &str| {
                if let Some(approval) = &approval {
                    repo.record(&approval["receipt"]["id"], commit, false)
                } else {
                    repo.call(
                        &repo.pm,
                        "merge.record",
                        json!({"project_id":repo.project,
                        "members":[{"task_id":id,"head":head}],"commit":commit}),
                    )
                }
            };
            assert_eq!(
                record(&"b".repeat(40)).unwrap_err().details["reason"],
                "commit_not_local"
            );
            assert_eq!(
                record(&head).unwrap_err().details["reason"],
                "not_on_target"
            );

            repo.git(&["switch", "main"]);
            match method {
                "merge" => {
                    if approved {
                        repo.commit("target.txt", "intervening work", "advance target");
                    }
                    repo.git(&["merge", "--no-ff", "--no-edit", "topic"]);
                }
                "squash" => {
                    repo.git(&["merge", "--squash", "topic"]);
                    repo.git(&["commit", "-m", "Squash feature"]);
                }
                "ff" => {
                    repo.git(&["merge", "--ff-only", "topic"]);
                }
                _ => unreachable!(),
            }
            let commit = repo.git(&["rev-parse", "HEAD"]);
            assert_eq!(
                record(&commit).unwrap_err().details["reason"],
                "not_on_target"
            );
            repo.git(&["push", "origin", "main"]);
            let result = record(&commit).unwrap();
            assert_eq!(result["receipt"]["method"], method);
            assert_eq!(result["receipt"]["approved_by"].is_null(), !approved);
            if !approved {
                let item = &result["receipt"]["items"][0];
                assert_eq!(item["state"], "pass", "{method}: {item}");
                assert_eq!(item["reason"], Value::Null);
                assert_eq!(item["evidence"]["commits"], json!([repo.base]));
                assert_eq!(result["receipt"]["target_before"], repo.base);
            } else if method == "merge" {
                assert_eq!(result["receipt"]["items"][0]["reason"], "behind");
            }
            let commits = result["receipt"]["members"][0]["commits"]
                .as_array()
                .unwrap();
            if method == "squash" {
                assert_eq!(commits, &[json!(commit)]);
            } else {
                assert_eq!(commits.len(), 2);
                assert_eq!(commits.last(), Some(&json!(second_commit)));
            }
            let detail = repo.detail(&id);
            assert_eq!(
                detail["close"]["size"],
                json!({"files":1,"added":1,"deleted":0})
            );
            assert_eq!(detail["merge"]["commit"], commit);
        }
    });
}

#[test]
fn merge_requires_explicit_recording_of_a_conflict_resolution_and_supports_reopening() {
    run(async {
        let repo = Repo::new().await;
        repo.commit("base.txt", "our work", "feature");
        let (id, head) = repo.task(None);
        repo.no_ci();
        repo.review(&id, &head, "approve", "Read base.txt");
        let approval = repo.approve(&[(&id, &head)]).unwrap();
        let receipt = &approval["receipt"]["id"];
        repo.git(&["switch", "main"]);
        repo.commit("base.txt", "other work", "advance target");
        let config = repo.path.parent().unwrap().join("global.gitconfig");
        assert!(
            !git_command(&repo.path, &config, &["merge", "--no-ff", "topic"])
                .status
                .success()
        );
        let resolved = repo.commit("base.txt", "combined work", "Resolve merge");
        repo.git(&["push", "origin", "main"]);
        assert_eq!(
            repo.record(receipt, &resolved, false).unwrap_err().details["reason"],
            "not_this_head"
        );
        let result = repo.record(receipt, &resolved, true).unwrap();
        assert_eq!(result["receipt"]["method"], "other");
        assert_eq!(
            result["receipt"]["members"][0]["items"][2]["reason"],
            "other_content"
        );
        let detail = repo.detail(&id);
        assert!(detail["close"]["accepted"].is_null());

        repo.call(
            &repo.pm,
            "task.reopen",
            json!({"task_id":id,"why":"Regression","regression":true}),
        )
        .unwrap();
        assert_eq!(repo.detail(&id)["earlier_closes"][0]["outcome"], "merged");
        repo.git(&["switch", "-C", "topic", "main"]);
        let fix = repo.commit("base.txt", "fixed", "Fix regression");
        repo.call(&repo.pm, "task.update", json!({"task_id":id,"head":fix}))
            .unwrap();
        repo.review(&id, &fix, "approve", "Read base.txt");
        let second = repo.approve(&[(&id, &fix)]).unwrap();
        repo.move_target(&fix);
        repo.record(&second["receipt"]["id"], &fix, false).unwrap();
        let detail = repo.detail(&id);
        assert_eq!(detail["close"]["rollback"], 1);
        assert_eq!(detail["close"]["reviews"], 1);
        assert_eq!(detail["merge"]["commit"], fix);
    });
}

#[test]
fn merge_guard_agrees_on_five_historical_merges_and_an_ungated_head() {
    use std::{io::Write, process::Stdio};

    // Only the original commit objects are needed for the ancestry and guard checks.
    // The checkout has its own clean tree and the GitHub replies are recorded.
    const PACK: &[u8] = include_bytes!("../../../tests/fixtures/ci_receipts/merge-history.pack");
    const SAMPLES: &str = include_str!("../../../tests/fixtures/ci_receipts/merge-history.json");
    const LEGACY: &str = r#"
        import cp from "node:child_process";
        import { syncBuiltinESMExports } from "node:module";
        import { pathToFileURL } from "node:url";
        const original = cp.execFileSync;
        const rows = JSON.parse(process.env.ADE_MERGE_HISTORY);
        cp.execFileSync = (program, args, options) => {
            if (program !== "gh") return original(program, args, options);
            const endpoint = args.find(arg => arg.startsWith("repos/"));
            if (endpoint.includes("/check-runs?")) {
                return JSON.stringify([{ check_runs: rows.map(row => row.check) }]);
            }
            // These merges predate the Claude path check. Both replies below are synthetic.
            if (rows.length) {
                const { run } = rows[0];
                const actions = "repos/ade-hq/ade/actions";
                const branch = encodeURIComponent(run.head_branch);
                const query = `branch=${branch}&event=push&head_sha=${run.head_sha}&per_page=100`;
                const id = run.id + 1;
                if (endpoint === `${actions}/workflows/claude-real.yml/runs?${query}`) {
                    return JSON.stringify({ workflow_runs: [{
                        ...run, id, path: ".github/workflows/claude-real.yml", conclusion: "success",
                    }] });
                }
                if (endpoint === `${actions}/runs/${id}/jobs?filter=latest&per_page=100`) {
                    return JSON.stringify({ jobs: [{
                        name: "Claude Code paths", head_sha: run.head_sha,
                        status: "completed", conclusion: "success",
                        steps: [{ name: "Claude Code not needed", conclusion: "success" }],
                    }] });
                }
            }
            const kind = endpoint.includes("/actions/jobs/") ? "job" : "run";
            const id = Number(endpoint.split("/").at(-1));
            const row = rows.find(row => row[kind].id === id);
            if (!row) throw Error("Missing recorded answer");
            return JSON.stringify(row[kind]);
        };
        syncBuiltinESMExports();
        await import(pathToFileURL(process.argv[1]).href);
    "#;

    run(async {
        let repo = Repo::new().await;
        let config = repo.path.parent().unwrap().join("global.gitconfig");
        let mut git = Command::new("git")
            .arg("unpack-objects")
            .current_dir(&repo.path)
            .env("GIT_CONFIG_GLOBAL", &config)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        git.stdin.take().unwrap().write_all(PACK).unwrap();
        assert!(git.wait().unwrap().success());

        let guard = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/merge-guard.mjs");
        for sample in serde_json::from_str::<Vec<Value>>(SAMPLES).unwrap() {
            let base = sample["base"].as_str().unwrap();
            let heads = sample["heads"].as_array().unwrap();
            let integration = heads.last().unwrap().as_str().unwrap();
            std::fs::write(repo.path.join(".git/shallow"), format!("{base}\n")).unwrap();
            repo.git(&["update-ref", "refs/heads/main", base]);
            let mut ids = Vec::<String>::new();
            for (index, head) in heads.iter().enumerate() {
                let head = head.as_str().unwrap();
                let name = format!("history-{index}");
                repo.git(&["update-ref", &format!("refs/heads/{name}"), head]);
                let task = repo.call(&repo.pm, "task.create", json!({
                    "project_id":repo.project,"kind":"implementation","title":sample["card"],
                })).unwrap();
                let id = task["task"]["id"].as_str().unwrap().to_owned();
                repo.db
                    .execute(
                        "UPDATE tasks SET branch = ?2, head = ?3, stacked_on = ?4 WHERE id = ?1",
                        params![id, name, head, ids.last()],
                    )
                    .unwrap();
                ids.push(id);
            }
            repo.policy("$.target", json!({"branch":"main","remote":null}));
            repo.policy("$.independence", json!("none"));
            repo.policy("$.refuse_attribution", json!(true));
            repo.ci();
            *repo.jobs.lock().unwrap() = Some(sample["rows"].as_array().unwrap().clone());
            let ids = ids.iter().map(String::as_str).collect::<Vec<_>>();
            let check = repo.check(&ids);
            let legacy = Command::new("node")
                .args(["--input-type=module", "--eval", LEGACY, "--"])
                .arg(&guard)
                .args([integration, integration])
                .current_dir(&repo.path)
                .env("GIT_CONFIG_GLOBAL", &config)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("ADE_MERGE_HISTORY", sample["rows"].to_string())
                .output()
                .unwrap();
            let err = String::from_utf8_lossy(&legacy.stderr);
            assert_eq!(check["integration_head"], integration);
            assert_eq!(
                check["ready"],
                legacy.status.success(),
                "{}: {check}, {err}",
                sample["card"]
            );
            let ready = sample["ready"].as_bool().unwrap();
            assert_eq!(legacy.status.success(), ready, "{}: {err}", sample["card"]);
            if !ready {
                assert!(err.contains("no gate check run on exact head"), "{err}");
                failure(&check, "ci_passed", "missing");
            }
        }
    });
}

#[test]
fn merge_records_a_fast_forward_from_an_intervening_local_target() {
    run(async {
        let repo = Repo::new().await;
        let intervening = repo.commit("feature.txt", "first", "first");
        let head = repo.commit("feature.txt", "second", "second");
        let (id, _) = repo.task(None);
        repo.policy("$.target", json!({"branch":"main","remote":null}));
        repo.no_ci();
        repo.review(&id, &head, "approve", "Read feature.txt");
        let approval = repo.approve(&[(&id, &head)]).unwrap();
        repo.git(&["update-ref", "refs/heads/main", &intervening]);
        repo.git(&["update-ref", "refs/heads/main", &head]);
        let recorded = repo
            .record(&approval["receipt"]["id"], &head, false)
            .unwrap();
        assert_eq!(recorded["receipt"]["method"], "ff");
        assert_eq!(recorded["receipt"]["items"][0]["reason"], "behind");
        assert_eq!(
            recorded["receipt"]["items"][0]["evidence"]["commits"],
            json!([intervening])
        );
    });
}

#[test]
fn merge_record_reaps_roles_from_the_committed_journal() {
    run(async {
        let repo = Repo::new().await;
        let head = repo.commit("feature.txt", "ready", "feature");
        let (task, _) = repo.task(None);
        repo.policy("$.target", json!({"branch":"main","remote":null}));
        repo.no_ci();
        repo.review(&task, &head, "approve", "Read feature.txt");
        let approval = repo.approve(&[(&task, &head)]).unwrap();
        let role_ids = [&repo.worker, &repo.reviewer].map(|caller| {
            let Some(TaskHolder::Role { role_id }) = crate::tasks::caller_holder(caller) else {
                unreachable!();
            };
            repo.db
                .execute(
                    "UPDATE roles SET started_by = '{\"kind\":\"cli\"}' WHERE id = ?1",
                    [&role_id],
                )
                .unwrap();
            repo.db
                .execute(
                    "UPDATE terminals SET state = 'exited' WHERE role_id = ?1",
                    [&role_id],
                )
                .unwrap();
            role_id
        });
        repo.git(&["update-ref", "refs/heads/main", &head]);
        let result = repo
            .record(&approval["receipt"]["id"], &head, false)
            .unwrap();
        assert_eq!(result["tasks"][0]["state"], "closed");
        timeout(BOUND, async {
            loop {
                if role_ids.iter().all(|role_id| {
                    repo.db
                        .query_row(
                            "SELECT removed_at IS NOT NULL FROM roles WHERE id = ?1",
                            [role_id],
                            |row| row.get::<_, bool>(0),
                        )
                        .unwrap()
                }) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("merge roles were reaped after the response");
    });
}

#[test]
fn merge_refuses_attribution_in_the_full_commit_message() {
    run(async {
        let repo = Repo::new().await;
        repo.commit("feature.txt", "work", "Add feature");
        let (id, head) = repo.task(None);
        repo.no_ci();
        repo.policy("$.refuse_attribution", json!(true));
        repo.review(&id, &head, "approve", "Read feature.txt");
        assert_eq!(repo.check(&[&id])["ready"], true);

        for line in [
            "Co-authored-by: Person <person@example.invalid>\nA final paragraph.",
            "* Generated by an AI tool",
        ] {
            repo.git(&["reset", "--hard", &head]);
            repo.git(&[
                "commit",
                "--allow-empty",
                "--cleanup=verbatim",
                "-m",
                &format!("Metadata\n\n{line}"),
            ]);
            let next = repo.git(&["rev-parse", "HEAD"]);
            repo.call(&repo.pm, "task.update", json!({"task_id":id,"head":next}))
                .unwrap();
            let check = repo.check(&[&id]);
            failure(&check, "no_attribution", "found");
            assert_eq!(
                check["members"][0]["items"][6]["evidence"]["commits"],
                json!([next])
            );
        }

        repo.git(&["reset", "--hard", &head]);
        repo.git(&[
            "commit",
            "--allow-empty",
            "-m",
            "Record delivery\n\nSigned-off-by: Human <human@openai.example.invalid>",
        ]);
        let signed = repo.git(&["rev-parse", "HEAD"]);
        repo.call(&repo.pm, "task.update", json!({"task_id":id,"head":signed}))
            .unwrap();
        assert_eq!(repo.check(&[&id])["ready"], true);
    });
}

#[test]
fn merge_carries_review_to_a_tree_equal_head_and_requires_fresh_ci() {
    run(async {
        let repo = Repo::new().await;
        repo.commit("feature.txt", "work", "feature");
        let (id, reviewed) = repo.task(None);
        repo.review(&id, &reviewed, "approve", "Read feature.txt");
        repo.ci();
        *repo.jobs.lock().unwrap() = Some(vec![gate(&reviewed, 1)]);
        assert_eq!(repo.check(&[&id])["ready"], true);

        repo.git(&["commit", "--allow-empty", "-m", "Record delivery"]);
        let head = repo.git(&["rev-parse", "HEAD"]);
        repo.call(&repo.pm, "task.update", json!({"task_id":id,"head":head}))
            .unwrap();
        let check = repo.check(&[&id]);
        assert_eq!(check["members"][0]["covered_by"][0]["how"], "carried");
        failure(&check, "ci_passed", "missing");
        *repo.jobs.lock().unwrap() = Some(vec![gate(&head, 2)]);
        assert_eq!(repo.check(&[&id])["ready"], true);

        let changed = repo.commit("feature.txt", "changed after review", "Change feature");
        repo.call(
            &repo.pm,
            "task.update",
            json!({"task_id":id,"head":changed}),
        )
        .unwrap();
        let check = repo.check(&[&id]);
        let failed = check["items"]
            .as_array()
            .unwrap()
            .iter()
            .chain(check["members"][0]["items"].as_array().unwrap())
            .filter(|item| matches!(item["state"].as_str(), Some("fail" | "pending")))
            .map(|item| {
                (
                    item["name"].as_str().unwrap(),
                    item["reason"].as_str().unwrap(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            failed,
            [("ci_passed", "missing"), ("review_approved", "stale")],
            "{check}"
        );
        assert_eq!(check["ready"], false);
    });
}

#[test]
fn merge_record_snapshots_the_close_of_each_member() {
    run(async {
        let repo = Repo::new().await;
        repo.commit("first.txt", "first", "first");
        let (first, first_head) = repo.task(None);
        repo.review(&first, &first_head, "changes", "Read first.txt");
        repo.call(
            &repo.pm,
            "review.resolve",
            json!({"task_id":first,"finding":"F1.1","action":"dropped","ref":"Follow-up was unnecessary"}),
        )
        .unwrap();
        repo.review(&first, &first_head, "approve", "Read first.txt");

        repo.git(&["switch", "-c", "upper"]);
        repo.commit("second.txt", "second", "second");
        let (second, second_head) = repo.task(Some(&first));
        repo.review(&second, &second_head, "approve", "Read second.txt");
        repo.ci();
        *repo.jobs.lock().unwrap() = Some(vec![gate(&second_head, 1)]);
        let approved = repo
            .approve(&[(&first, &first_head), (&second, &second_head)])
            .unwrap();
        let approval = &approved["receipt"];
        assert!(approval["members"][0].get("close").is_none());

        repo.move_target(&second_head);
        let recorded = repo.record(&approval["id"], &second_head, false).unwrap();
        let receipt = &recorded["receipt"];
        for (index, (id, reviews, serious)) in
            [(&first, 2, 1), (&second, 1, 0)].into_iter().enumerate()
        {
            let snapshot = &receipt["members"][index]["close"];
            let detail = repo.detail(id);
            assert_eq!(snapshot["outcome"], "merged");
            assert_eq!(snapshot["gate"]["result"], "pass");
            assert_eq!(snapshot["gate"]["head"], second_head);
            assert_eq!(snapshot["reviews"], reviews);
            assert_eq!(snapshot["serious"], serious);
            assert_eq!(snapshot["rollback"], 0);
            assert_eq!(snapshot, &detail["close"]);
            assert_eq!(detail["merge"], *receipt);
        }
    });
}
