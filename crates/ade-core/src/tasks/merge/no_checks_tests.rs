//! What a merge waits for in a GitHub repository that has no checks (tasks.md 5.3, strictness.md 2).

use super::*;
use crate::wire::accounts::AccountSignIn;

impl Repo {
    /// A project with models of two makers, and an author of the other maker than the reviewer.
    async fn of_two_makers() -> Self {
        let repo = Self::new().await;
        let interval = std::time::Duration::from_millis(10);
        repo.core.service.ci.set_test_read_interval(interval);
        for (position, id, client) in [
            (0, "0198c000-0000-7000-8000-0000000000c1", "claude_code"),
            (1, "0198c000-0000-7000-8000-0000000000c2", "codex"),
        ] {
            add_account(&repo.core.database(), &repo.project, id, client, position);
        }
        let sign_in = json!(AccountSignIn::default()).to_string();
        repo.db
            .execute("UPDATE accounts SET sign_in = ?1", [sign_in])
            .unwrap();
        let author = "UPDATE roles SET client = 'claude_code' WHERE key = 'builder'";
        repo.db.execute(author, []).unwrap();
        repo
    }

    fn choose(&self, step: &Value) {
        let chosen = json!({"project_id":self.project,"step":step});
        self.call(&Caller::Owner, "strictness.set", chosen).unwrap();
    }
}

/// Event: a private repository on GitHub has no workflow, and no app reports checks there.
#[test]
fn a_repository_without_checks_and_the_merge() {
    run(async {
        let repo = Repo::of_two_makers().await;
        repo.commit("feature.txt", "work", "feature");
        let (id, head) = repo.task(None);
        repo.review(&id, &head, "approve", "Read feature.txt");

        // The policy that every project on GitHub starts with waits for a check that never comes.
        failure(&repo.check(&[&id]), "ci_passed", "missing");
        repo.no_ci();
        assert_eq!(repo.check(&[&id])["ready"], true);

        // So does "careful" where the policy asks for no checks.
        repo.choose(&json!("careful"));
        failure(&repo.check(&[&id]), "ci_passed", "missing");
        let refused = repo.approve(&[(&id, &head)]).unwrap_err();
        assert_eq!(refused.code, ErrorCode::MergeRefused);
        assert_eq!(
            refused.details["items"],
            json!([{"name":"ci_passed","task_id":null,"reason":"missing"}])
        );
        repo.choose(&Value::Null);
        assert_eq!(repo.check(&[&id])["ready"], true);
    });
}
