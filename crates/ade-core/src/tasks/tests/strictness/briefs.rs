//! The brief of a task names the step of that task (strictness.md 5).

use super::*;

fn write(shop: &Shop<'_>, by: &Caller, op: &str, args: &Value) -> Value {
    let id = Uuid::now_v7();
    shop.send(by, json!({"t":"req","id":1,"op":op,"op_id":id,"args":args}))
        .unwrap()
}

fn create(shop: &Shop<'_>, by: &Caller, more: Value) -> Value {
    let mut args = json!({"project_id":shop.project,"kind":"research","title":"Copy it"});
    for (name, value) in more.as_object().unwrap() {
        args[name] = value.clone();
    }
    write(shop, by, "task.create", &args)["task"]["id"].clone()
}

/// Gives the task on and returns the brief.
fn brief(shop: &Shop<'_>, by: &Caller, to: &Caller, task: &Value, purpose: &str) -> String {
    let to = crate::tasks::caller_holder(to);
    let args = json!({"task_id":task,"to":to,"purpose":purpose});
    let given = write(shop, by, "task.dispatch", &args);
    Connection::open(shop.core.database())
        .unwrap()
        .query_row(
            "SELECT text FROM messages WHERE json_extract(notice, '$.assignment_id') = ?1",
            [given["assignment_id"].as_str().unwrap()],
            |row| row.get(0),
        )
        .unwrap()
}

fn assert_says(brief: &str, says: &[&str], silent: &[&str]) {
    for words in says {
        assert!(brief.contains(words), "{words}: {brief}");
    }
    for words in silent {
        assert!(!brief.contains(words), "{words}: {brief}");
    }
}

const MARK_CRITICAL: &str = "\nMark a task that touches money as critical.\n";

/// Event: the shop is worked on carefully, and one branch of it is a trial on a test server.
#[test]
fn a_brief_names_the_step_of_its_own_task() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        shop.account("0198c000-0000-7000-8000-0000000000c1", "claude_code", 0);
        shop.account("0198c000-0000-7000-8000-0000000000c2", "codex", 1);
        let db = Connection::open(core.database()).unwrap();
        let role = |key: &str, set: &str| running_role(&db, &shop.project, key, set);
        let pm = role("planner", "pm");
        let lead = role("developer", "lead");
        let worker = role("builder", "worker");
        let reviewer = role("reader", "reviewer");

        let task = create(&shop, &pm, json!({}));
        let plain = brief(&shop, &pm, &role("first", "worker"), &task, "work");
        assert_says(
            &plain,
            &["Do all that was asked"],
            &["Strictness", "Compare"],
        );

        std::fs::write(core.root.path().join("refs"), "refs/heads/try\n").unwrap();
        // The day on which the person sets it, in UTC.
        let set = |step: &str, more: Value| {
            let set = shop.set(&Caller::Owner, json!(step), more).unwrap();
            set["strictness"]["at"].as_str().unwrap()[..10].to_owned()
        };
        let careful = set("careful", json!({}));
        let day = set("draft", json!({"branch":"try"}));
        let draft = format!(
            "\nStrictness draft, set by the person on {day} for the branch try: this place may break and lose its data.\nWrite and run no tests. Nobody reviews this"
        );

        let order = create(&shop, &pm, json!({"target":"try"}));
        let to_lead = brief(&shop, &pm, &lead, &order, "lead");
        assert_says(&to_lead, &[&draft, MARK_CRITICAL], &["careful"]);
        let part = create(&shop, &lead, json!({"parent_id":order}));
        let to_worker = brief(&shop, &lead, &worker, &part, "work");
        assert_says(&to_worker, &[&draft], &["careful", MARK_CRITICAL]);
        let args = json!({"task_id":part,"result":"ready","summary":"Done","report":"Report",
            "not_done":[]});
        write(&shop, &worker, "task.return", &args);
        let to_reviewer = brief(&shop, &lead, &reviewer, &part, "review");
        assert_says(
            &to_reviewer,
            &["\nThe author worked at draft. Ask for no tests and no extra guards.\n"],
            &["careful", "Strictness"],
        );

        let ordinary = create(&shop, &pm, json!({}));
        let ordinary_brief = brief(&shop, &pm, &role("third", "worker"), &ordinary, "work");
        let careful =
            format!("\nStrictness careful, set by the person on {careful} for this project.\n");
        let checks = "A model of another maker reviews it. The merge waits for CI on its commit. CI runs the whole suite. Skip a local full-suite run when CI runs it. If this repository has no CI, run the whole suite yourself once.";
        let checksum = "Compare the checksum of every file you download or hand over; on a server the version and the sums of the build's files; after a copy the sums; after a move of data the rows and the totals of money; of a screen, phone and computer, before and after.";
        assert_says(
            &ordinary_brief,
            &[&careful, checks, "This task has up to 2 review rounds."],
            &["Strictness draft", "Compare the checksum"],
        );
        let critical = create(
            &shop,
            &pm,
            json!({"kind":"critical","title":"Payment flow"}),
        );
        let critical_brief = brief(&shop, &pm, &role("fourth", "worker"), &critical, "work");
        assert_says(
            &critical_brief,
            &[
                &careful,
                checks,
                checksum,
                "Write the test first, then the code. Every amount the code computes has a test.",
                "This task has up to 4 review rounds.",
            ],
            &["Strictness draft"],
        );
    });
}

/// Event: a payment and a new button are given out on the same day.
#[test]
fn at_usual_a_critical_task_names_another_reviewer_where_there_is_one() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        shop.account("0198c000-0000-7000-8000-0000000000c1", "claude_code", 0);
        shop.set(&Caller::Owner, json!("usual"), json!({})).unwrap();
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &shop.project, "planner", "pm");
        let lead = running_role(&db, &shop.project, "developer", "lead");
        const ONE: &str = " One other agent reviews it. The merge";
        const APART: &str = " One other agent reviews it; a task marked critical gets a model of another maker. The merge";
        const OTHER: &str = " A model of another maker reviews it. The merge";

        let alone = create(&shop, &pm, json!({}));
        let said = brief(&shop, &pm, &lead, &alone, "lead");
        assert_says(&said, &[ONE], &[]);
        shop.account("0198c000-0000-7000-8000-0000000000c2", "codex", 1);
        let order = create(&shop, &pm, json!({}));
        let said = brief(&shop, &pm, &lead, &order, "lead");
        assert_says(&said, &[APART], &[]);
        for (kind, line) in [("research", ONE), ("critical", OTHER)] {
            let part = create(&shop, &lead, json!({"parent_id":order,"kind":kind}));
            let worker = running_role(&db, &shop.project, kind, "worker");
            let said = brief(&shop, &lead, &worker, &part, "work");
            assert_says(&said, &[line], &["marked critical gets"]);
        }
    });
}
