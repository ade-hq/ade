//! What a merge of several tasks asks for (strictness.md 3).

use super::*;
use crate::usage::fixture::Fixture;

const PROJECT: &str = "0198c000-0000-7000-8000-0000000000a1";
const LOWER: &str = "0198c000-0000-7000-8000-0000000000b1";
const UPPER: &str = "0198c000-0000-7000-8000-0000000000b2";
const OUTSIDE: &str = "0198c000-0000-7000-8000-0000000000b3";

struct Shop(Fixture);

impl Shop {
    fn new() -> Self {
        let shop = Self(Fixture::new());
        shop.0.project(PROJECT, 0, false);
        let policy = json!({
            "prefix":"SHOP","target":{"branch":"main","remote":null},"independence":"role",
            "max_review_rounds":2,"handin":{"pushed":false,"ci":{"mode":"none"}},
            "ci":{"mode":"none"},"refuse_attribution":false,"require_files_named":false
        });
        shop.execute(&format!(
            "UPDATE projects SET agent_mode = 'team', task_policy = '{policy}'"
        ));
        shop
    }

    fn execute(&self, sql: &str) {
        self.0
            .with(|store| store.connection().execute_batch(sql).unwrap());
    }

    /// An open task that offers the commit `letter`.
    fn offers(&self, id: &str, key: &str, letter: &str) {
        let head = letter.repeat(40);
        self.execute(&format!(
            "INSERT INTO tasks (id, project_id, key, title, kind, state, last_step, created_by,
               created_at, opened_at, updated_at, head)
             VALUES ('{id}', '{PROJECT}', '{key}', 'Task', 'implementation', 'open', 'pm',
               '{{\"kind\":\"owner\"}}', 0, 0, 0, '{head}')"
        ));
    }

    fn choose(&self, id: &str, step: &str) {
        let chosen = json!({"step":step,"by":{"kind":"owner"},"at":"2026-01-02T03:04:05.000Z"});
        self.execute(&format!(
            "UPDATE tasks SET strictness = '{chosen}' WHERE id = '{id}'"
        ));
    }

    fn goes_to(&self, id: &str, branch: &str) {
        let target = json!({"branch":branch,"remote":null});
        self.execute(&format!(
            "UPDATE tasks SET target = '{target}' WHERE id = '{id}'"
        ));
    }

    fn close(&self, id: &str) {
        self.execute(&format!(
            "UPDATE tasks SET state = 'closed', closed_at = 1 WHERE id = '{id}'"
        ));
    }

    /// The branch these tasks are merged into, and the checks the merge waits for.
    fn load(&self, ids: &[&str]) -> Result<(String, TaskCiChecks), TaskFault> {
        let ids: Vec<_> = ids.iter().map(|id| (*id).to_owned()).collect();
        self.0.with(|store| {
            Input::load(store, &Caller::Owner, "merge.check", PROJECT, &ids, None)
                .map(|input| (input.target.branch, input.ci))
        })
    }

    fn branch(&self, ids: &[&str]) -> String {
        self.load(ids).unwrap().0
    }

    fn checks(&self, ids: &[&str]) -> TaskCiChecks {
        self.load(ids).unwrap().1
    }

    /// The branches named by the refusal of these tasks.
    fn refused(&self, ids: &[&str]) -> Vec<String> {
        let refused = self.load(ids).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Conflict);
        assert_eq!(refused.details["reason"], "other_target");
        let targets = refused.details["targets"].as_array().unwrap().iter();
        targets
            .map(|target| target["branch"].as_str().unwrap().to_owned())
            .collect()
    }
}

#[test]
fn a_merge_asks_for_the_checks_of_its_strictest_task() {
    let shop = Shop::new();
    let stack = [LOWER, UPPER];
    shop.offers(LOWER, "SHOP-1", "a");
    shop.offers(UPPER, "SHOP-2", "b");
    assert_eq!(shop.checks(&stack), TaskCiChecks::None);

    shop.choose(LOWER, "careful");
    assert_eq!(shop.checks(&stack), TaskCiChecks::All);
    shop.choose(UPPER, "draft");
    assert_eq!(shop.checks(&stack), TaskCiChecks::All);
    shop.choose(LOWER, "draft");
    assert_eq!(shop.checks(&stack), TaskCiChecks::None);

    // The commit that is merged is offered by a stricter task outside the merge too.
    shop.offers(OUTSIDE, "SHOP-3", "b");
    shop.choose(OUTSIDE, "careful");
    assert_eq!(shop.checks(&stack), TaskCiChecks::All);
}

#[test]
fn a_merge_goes_into_one_branch() {
    let shop = Shop::new();
    shop.offers(LOWER, "SHOP-1", "a");
    shop.offers(UPPER, "SHOP-2", "b");
    assert_eq!(shop.branch(&[LOWER, UPPER]), "main");

    shop.goes_to(LOWER, "try");
    assert_eq!(shop.refused(&[LOWER, UPPER]), ["try", "main"]);
    assert_eq!(shop.branch(&[LOWER]), "try");
    assert_eq!(shop.branch(&[UPPER]), "main");
    shop.goes_to(UPPER, "try");
    assert_eq!(shop.branch(&[LOWER, UPPER]), "try");

    // One commit cannot be on its way to two branches, also when only one task is merged.
    shop.execute(&format!(
        "UPDATE tasks SET head = (SELECT head FROM tasks WHERE id = '{LOWER}')"
    ));
    assert_eq!(shop.branch(&[LOWER]), "try");
    shop.goes_to(UPPER, "main");
    assert_eq!(shop.refused(&[LOWER]), ["try", "main"]);
    shop.close(UPPER);
    assert_eq!(shop.branch(&[LOWER]), "try");
}

/// Event: the lower commit of a stack is the work of another open task as well.
#[test]
fn a_stack_asks_who_offers_each_of_its_commits() {
    let shop = Shop::new();
    let stack = [LOWER, UPPER];
    shop.offers(LOWER, "SHOP-1", "a");
    shop.offers(UPPER, "SHOP-2", "b");
    shop.offers(OUTSIDE, "SHOP-3", "a");
    assert_eq!(
        shop.load(&stack).unwrap(),
        ("main".into(), TaskCiChecks::None)
    );

    shop.choose(OUTSIDE, "careful");
    assert_eq!(shop.checks(&stack), TaskCiChecks::All);
    shop.goes_to(OUTSIDE, "release");
    assert_eq!(shop.refused(&stack), ["main", "release"]);
    shop.close(OUTSIDE);
    assert_eq!(
        shop.load(&stack).unwrap(),
        ("main".into(), TaskCiChecks::None)
    );
}
