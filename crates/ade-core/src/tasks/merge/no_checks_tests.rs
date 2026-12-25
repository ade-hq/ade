//! What a merge waits for in a GitHub repository that has no checks (tasks.md 5.3, strictness.md 2).

use std::{collections::HashMap, time::Duration};

use super::*;
use crate::{
    supervisor::{now, timestamp},
    tasks::ci_receipts::{prepare_wait, read_in_background},
    wire::{accounts::AccountSignIn, tasks::TaskCiState},
};

/// A commit, and the last word of the endpoint's path.
type Request = (String, String);

/// What GitHub answers and what it was asked. None: it does not answer. Everything else is empty.
#[derive(Clone, Default)]
struct Hub {
    answers: Arc<Mutex<HashMap<Request, Option<Value>>>>,
    asked: Arc<Mutex<Vec<Request>>>,
}

impl Hub {
    fn answer(&self, commit: &str, what: &str, answer: Option<Value>) {
        let mut answers = self.answers.lock().unwrap();
        answers.insert((commit.into(), what.into()), answer);
    }

    fn forget(&self, commit: &str, what: &str) {
        let mut answers = self.answers.lock().unwrap();
        answers.remove(&(commit.into(), what.into()));
    }

    fn reply(&self, commit: &str, what: &str) -> Option<Value> {
        let request = (commit.to_owned(), what.to_owned());
        self.asked.lock().unwrap().push(request.clone());
        let answers = self.answers.lock().unwrap();
        answers.get(&request).cloned().unwrap_or_else(|| {
            Some(match what {
                "check-runs" => json!([{"check_runs":[]}]),
                "check-suites" => json!([{"check_suites":[]}]),
                // So GitHub answers for a commit without any status.
                "status" => json!({"state":"pending","total_count":0}),
                _ => panic!("no request for {what}"),
            })
        })
    }

    fn asked(&self) -> Vec<Request> {
        self.asked.lock().unwrap().clone()
    }

    fn asked_about(&self, commit: &str) -> usize {
        let asked = self.asked.lock().unwrap();
        asked.iter().filter(|(sha, _)| sha == commit).count()
    }
}

fn suite(app: &str, checks: u64, minutes: i64) -> Value {
    let created = timestamp(now() - minutes * 60_000);
    json!([{"check_suites":[
        {"app":{"slug":app},"latest_check_runs_count":checks,"created_at":created}
    ]}])
}

fn statuses(count: u64) -> Value {
    json!({"state":"pending","total_count":count})
}

fn item(state: &str, reason: &str) -> Value {
    json!({"name":"ci_passed","state":state,"reason":reason,"evidence":{}})
}

impl Repo {
    fn hub(&self) -> Hub {
        self.core
            .service
            .ci
            .set_test_read_interval(Duration::from_millis(10));
        let hub = Hub::default();
        let replies = hub.clone();
        self.core.machine.register_program(
            self.path.with_file_name("gh"),
            Arc::new(move |ctx: ProcCtx, args| {
                if args.first().is_some_and(|arg| arg == "auth") {
                    ctx.write_out(b"fixture-only\n").unwrap();
                    ctx.exit(0);
                    return;
                }
                let endpoint = args.iter().find(|arg| arg.starts_with("repos/"));
                let path: Vec<_> = endpoint.unwrap().split(['/', '?']).collect();
                // The commit's runs and the overview are asked for in the background.
                let answer = (path[3] == "commits").then(|| replies.reply(path[4], path[5]));
                if let Some(answer) = answer.flatten() {
                    ctx.write_out(answer.to_string().as_bytes()).unwrap();
                    ctx.exit(0);
                } else {
                    ctx.exit(1);
                }
            }),
        );
        hub
    }

    /// Models of two makers, and an author of the other maker than the reviewer.
    fn two_makers(&self) {
        for (position, id, client) in [
            (0, "0198c000-0000-7000-8000-0000000000c1", "claude_code"),
            (1, "0198c000-0000-7000-8000-0000000000c2", "codex"),
        ] {
            add_account(&self.core.database(), &self.project, id, client, position);
        }
        let sign_in = json!(AccountSignIn::default()).to_string();
        self.db
            .execute("UPDATE accounts SET sign_in = ?1", [sign_in])
            .unwrap();
        let author = "UPDATE roles SET client = 'claude_code' WHERE key = 'builder'";
        self.db.execute(author, []).unwrap();
    }

    fn choose(&self, step: &Value) {
        let chosen = json!({"project_id":self.project,"step":step});
        self.call(&Caller::Owner, "strictness.set", chosen).unwrap();
    }

    fn ci_item(&self, id: &str) -> Value {
        self.check(&[id])["items"][1].clone()
    }
}

/// Event: a private repository on GitHub has no workflow, and no app reports checks there.
#[test]
fn a_repository_without_checks_and_the_merge() {
    run(async {
        let repo = Repo::new().await;
        repo.two_makers();
        let hub = repo.hub();
        let (none, missing) = (item("not_required", "no_checks"), item("fail", "missing"));
        // GitHub's own jobs on the default branch say nothing about the commit.
        hub.answer(
            &repo.base,
            "check-suites",
            Some(suite("github-actions", 2, 600)),
        );
        repo.commit("feature.txt", "work", "feature");
        let (id, head) = repo.task(None);
        repo.review(&id, &head, "approve", "Read feature.txt");

        // The policy that every project on GitHub starts with asks for all checks.
        let check = repo.check(&[&id]);
        assert_eq!(check["items"][1], none);
        assert_eq!(check["ready"], true);
        let task = repo.detail(&id);
        assert_eq!(task["ci"], "none");
        assert_eq!(task["ci_reason"], "no_checks");
        let store = repo.core.service.store_handle().unwrap();
        let args = json!({"for":[{"kind":"ci","project_id":repo.project,"head":head}],"wait_ms":0});
        let args = serde_json::from_value(args).unwrap();
        let wait = prepare_wait(&repo.core.service, &repo.pm, &args).unwrap();
        let refused = wait.met(&store.lock().unwrap()).unwrap_err();
        assert_eq!(refused.message, "This repository has no checks");
        assert_eq!(refused.details["reason"], "no_checks");
        drop(wait);

        // A person's "none" keeps its own words.
        repo.no_ci();
        assert_eq!(repo.ci_item(&id)["reason"], Value::Null);
        assert_eq!(repo.detail(&id)["ci_reason"], Value::Null);

        // "Careful" asks for all checks where the policy asks for none, and waits for what may
        // still come.
        repo.choose(&json!("careful"));
        let check = repo.check(&[&id]);
        assert_eq!(check["items"][1], none);
        assert_eq!(check["ready"], true, "{check}");
        for (what, answer, expected) in [
            ("check-suites", Some(suite("outside", 0, 1)), &missing),
            ("check-suites", Some(suite("outside", 0, 11)), &none),
            ("check-suites", Some(suite("outside", 1, 11)), &missing),
            (
                "check-suites",
                Some(suite("github-actions", 0, 11)),
                &missing,
            ),
            ("check-suites", None, &missing),
            ("status", Some(statuses(1)), &missing),
            ("status", None, &missing),
        ] {
            hub.answer(&head, what, answer.clone());
            assert_eq!(&repo.ci_item(&id), expected, "{what}: {answer:?}");
            hub.forget(&head, what);
        }

        // Checks that the policy names are waited for, and nothing more is asked. The first check
        // lets a reading by the earlier policy end.
        repo.ci();
        assert_eq!(repo.ci_item(&id), missing);
        let before = hub.asked().len();
        assert_eq!(repo.ci_item(&id), missing);
        let asked = hub.asked();
        assert!(asked[before..].iter().all(|(_, what)| what == "check-runs"));

        repo.choose(&Value::Null);
        repo.policy("$.ci", json!({"mode":"all"}));
        let approved = repo.approve(&[(&id, &head)]).unwrap();
        assert_eq!(approved["receipt"]["items"][1], none);
        repo.move_target(&head);
        repo.record(&approved["receipt"]["id"], &head, false)
            .unwrap();
        // The next core has read nothing yet, and never reads the commit of a closed task.
        let reference = serde_json::from_value(json!({"task_id":id})).unwrap();
        let closed = store.lock().unwrap().task(&reference).unwrap().unwrap();
        assert_eq!(closed.summary.ci, TaskCiState::None);
    });
}

/// Event: a branch brings the first workflow, and a later one deletes it, while a pull request
/// still runs that of the target.
#[test]
fn a_workflow_on_either_side_keeps_the_lock_without_a_request() {
    run(async {
        let repo = Repo::new().await;
        let hub = repo.hub();
        let missing = item("fail", "missing");
        let workflow = ".github/workflows/ci.yaml";
        std::fs::create_dir_all(repo.path.join(".github/workflows")).unwrap();
        let added = repo.commit(workflow, "on: push", "ci");
        let (id, _) = repo.task(None);
        assert_eq!(repo.ci_item(&id), missing);

        repo.move_target(&added);
        repo.git(&["rm", workflow]);
        repo.git(&["commit", "-m", "no ci"]);
        let head = repo.git(&["rev-parse", "HEAD"]);
        let update = json!({"task_id":id,"head":head});
        repo.call(&repo.pm, "task.update", update).unwrap();
        assert_eq!(repo.ci_item(&id), missing);
        assert!(hub.asked().iter().all(|(_, what)| what == "check-runs"));
    });
}

/// Event: a service outside GitHub Actions reports on every commit, some minutes after the push.
#[test]
fn what_reports_on_the_target_is_waited_for_on_the_commit() {
    run(async {
        let repo = Repo::new().await;
        let hub = repo.hub();
        repo.commit("feature.txt", "work", "feature");
        let tree = format!("{}^{{tree}}", repo.base);
        let (id, _) = repo.task(None);
        for (what, answer) in [
            ("check-suites", None),
            ("check-suites", Some(suite("outside", 1, 600))),
            ("status", None),
            ("status", Some(statuses(1))),
        ] {
            let message = format!("{what}, answered: {}", answer.is_some());
            let tip = repo.git(&["commit-tree", "-m", &message, &tree]);
            hub.answer(&tip, what, answer.clone());
            repo.git(&["update-ref", "refs/remotes/origin/main", &tip]);
            assert_eq!(repo.ci_item(&id), item("fail", "missing"), "{message}");
            // An answer is used again, and a missing one is asked for again.
            let asked = hub.asked_about(&tip);
            assert_eq!(repo.ci_item(&id), item("fail", "missing"), "{message}");
            assert_eq!(hub.asked_about(&tip) > asked, answer.is_none(), "{message}");
        }
    });
}

/// Event: a merge moves the target and its CI reports a minute later. Then the next task is checked
/// before its own commit has a report.
#[test]
fn a_merge_asks_anew_what_reports_on_the_target() {
    run(async {
        let repo = Repo::new().await;
        let hub = repo.hub();
        repo.commit("feature.txt", "work", "feature");
        let (id, head) = repo.task(None);
        assert_eq!(repo.ci_item(&id), item("not_required", "no_checks"));
        let background = || read_in_background(&repo.core.service, &repo.project, &head).state;

        // The background uses the answer again.
        let asked = hub.asked_about(&repo.base);
        assert_eq!(background(), TaskCiState::None);
        assert_eq!(hub.asked_about(&repo.base), asked);

        hub.answer(&repo.base, "status", Some(statuses(1)));
        assert_eq!(repo.ci_item(&id), item("fail", "missing"));
        // It goes by what the merge was told.
        assert_eq!(background(), TaskCiState::Missing);
        assert_eq!(repo.detail(&id)["ci"], "missing");
    });
}
