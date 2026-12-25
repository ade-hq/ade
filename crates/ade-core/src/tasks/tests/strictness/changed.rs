//! A role at work hears that its own step is another one now (strictness.md 5).

use super::*;

const FROM_NOW: &str = "It counts from now on, also for work you have begun. Do not redo what is finished, and stop waiting for what it no longer asks for.";

/// The notice of a changed step, while its role has not read it.
#[derive(Debug)]
struct Letter {
    id: String,
    to: String,
    text: String,
}

fn unread(shop: &Shop<'_>) -> Vec<Letter> {
    let db = Connection::open(shop.core.database()).unwrap();
    let mut letters = db
        .prepare(
            "SELECT id, to_role_id, text FROM messages WHERE state = 'queued'
             AND json_extract(notice, '$.event') = 'strictness_changed' ORDER BY id",
        )
        .unwrap();
    let letters = letters.query_map([], |row| {
        Ok(Letter {
            id: row.get(0)?,
            to: row.get(1)?,
            text: row.get(2)?,
        })
    });
    letters.unwrap().map(Result::unwrap).collect()
}

/// These roles alone have a letter, which begins like this.
fn assert_told(shop: &Shop<'_>, expected: &[(&Caller, String)]) -> Vec<Letter> {
    let letters = unread(shop);
    assert_eq!(letters.len(), expected.len(), "{letters:#?}");
    for (role, begins) in expected {
        let letter = letters.iter().find(|letter| letter.to == id(role));
        let text = &letter.expect("a letter to this role").text;
        assert!(text.starts_with(begins.as_str()), "{begins}\n---\n{text}");
    }
    letters
}

fn id(role: &Caller) -> &str {
    let Caller::Role { role_id, .. } = role else {
        unreachable!("a role")
    };
    role_id
}

/// What the picker reads of the roles that do not know yet.
fn unread_by(shop: &Shop<'_>) -> Value {
    let args = json!({"project_id":shop.project});
    let message = json!({"t":"req","id":1,"op":"strictness.get","args":args});
    shop.send(&Caller::Owner, message).unwrap()["unread"].clone()
}

fn write(shop: &Shop<'_>, by: &Caller, op: &str, args: &Value) -> Value {
    let id = Uuid::now_v7();
    shop.send(by, json!({"t":"req","id":1,"op":op,"op_id":id,"args":args}))
        .unwrap()
}

fn task(shop: &Shop<'_>, by: &Caller, more: Value) -> Value {
    let mut args = json!({"project_id":shop.project,"kind":"research","title":"Copy it"});
    for (name, value) in more.as_object().unwrap() {
        args[name] = value.clone();
    }
    write(shop, by, "task.create", &args)["task"].clone()
}

fn give(shop: &Shop<'_>, by: &Caller, to: &Caller, task: &Value, purpose: &str) {
    let to = crate::tasks::caller_holder(to);
    let args = json!({"task_id":task["id"],"to":to,"purpose":purpose});
    write(shop, by, "task.dispatch", &args);
}

/// Everything in the role's mailbox. Reading a notice confirms it.
fn read(shop: &Shop<'_>, role: &Caller) -> Vec<Value> {
    let principal = crate::tasks::tests::mail::principal(shop.core, role);
    let message = json!({"t":"req","id":1,"op":"mail.inbox","args":{}});
    let read = shop.send_as(role, &principal, message).unwrap();
    read["messages"].as_array().unwrap().clone()
}

/// The day on which the person set it, in UTC.
fn day(set: &Value) -> String {
    set["strictness"]["at"].as_str().unwrap()[..10].to_owned()
}

/// Event: the person lets the trial on a test server go faster while a lead and its worker are at
/// it, and thinks better of it twice.
#[test]
fn a_press_is_told_to_the_roles_that_go_by_it_and_a_newer_one_rewrites_the_letter() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        let on_try = json!({"branch":"try"});
        std::fs::write(core.root.path().join("refs"), "refs/heads/try\n").unwrap();
        shop.set(&owner, json!("usual"), json!({})).unwrap();
        shop.set(&owner, json!("fast"), on_try.clone()).unwrap();
        let db = Connection::open(core.database()).unwrap();
        let role = |key: &str, set: &str| running_role(&db, &shop.project, key, set);
        let pm = role("planner", "pm");
        let lead = role("developer", "lead");
        let worker = role("builder", "worker");
        // Their own step stays.
        role("tester", "worker");
        role("reader", "reviewer");
        let order = task(&shop, &pm, json!({"target":"try"}));
        give(&shop, &pm, &lead, &order, "lead");
        let part = task(&shop, &lead, json!({"parent_id":order["id"]}));
        give(&shop, &lead, &worker, &part, "work");
        assert!(unread(&shop).is_empty());
        assert_eq!(unread_by(&shop), Value::Null);

        let expected = |said: String| {
            let (order, part) = (order["key"].as_str(), part["key"].as_str());
            let (order, part) = (order.unwrap(), part.unwrap());
            [
                (&pm, format!("For {order}:\n{said}")),
                (&lead, format!("For {order}, {part}:\n{said}")),
                (&worker, said),
            ]
        };
        let set = shop.set(&owner, json!("draft"), on_try.clone()).unwrap();
        let day = day(&set);
        let first = assert_told(
            &shop,
            &expected(format!(
                "The person changed how strict to work for the branch try: draft, was fast. {FROM_NOW}\nStrictness draft, set by the person on {day} for the branch try: this place may break and lose its data.\nWrite and run no tests. "
            )),
        );
        let mut roles = [&pm, &lead, &worker].map(|role| id(role).to_owned());
        roles.sort();
        assert_eq!(unread_by(&shop), json!(roles));

        // The PM proposes another one, and the person presses yes.
        let asked = shop.propose(&pm, json!("usual"), "Rather with tests.");
        let card = asked.unwrap_err().details["approval_id"].clone();
        shop.answer(card.as_str().unwrap(), "approve").unwrap();
        let second = assert_told(
            &shop,
            &expected(format!(
                "The person changed how strict to work for the branch try: usual, was fast. {FROM_NOW}\nStrictness usual, for the branch try since "
            )),
        );
        let ids = |letters: &[Letter]| -> Vec<_> {
            let ids = letters.iter().map(|letter| letter.id.clone());
            ids.collect()
        };
        assert_eq!(ids(&second), ids(&first));

        // It is the step that they last heard of.
        shop.set(&owner, json!("fast"), on_try).unwrap();
        assert!(unread(&shop).is_empty());
        assert_eq!(unread_by(&shop), Value::Null);
        let closed = "SELECT count(*) FROM messages WHERE state = 'acked' AND deliveries = 0
            AND json_extract(notice, '$.event') = 'strictness_changed'";
        let closed: i64 = db.query_row(closed, [], |row| row.get(0)).unwrap();
        assert_eq!(closed, 3);
    });
}

/// Events: the person moves a task to the trial and makes the trial the target of the project; its
/// branch is merged and deleted; they take the project's step away; a second trial ends with the
/// project aimed at main again.
#[test]
fn a_step_that_moves_without_a_press_is_told_as_such() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        let refs = core.root.path().join("refs");
        std::fs::write(&refs, "refs/heads/try\n").unwrap();
        shop.set(&owner, json!("usual"), json!({})).unwrap();
        let set = shop.set(&owner, json!("draft"), json!({"branch":"try"}));
        let day = day(&set.unwrap());
        let db = Connection::open(core.database()).unwrap();
        let role = |key: &str, set: &str| running_role(&db, &shop.project, key, set);
        let pm = role("planner", "pm");
        let worker = role("builder", "worker");
        let tester = role("tester", "worker");
        let work = task(&shop, &pm, json!({}));
        give(&shop, &pm, &worker, &work, "work");
        let of_task = format!("For {}:\n", work["key"].as_str().unwrap());
        const OF_FOLDER: &str = "For your work without a task:\n";
        let everybody_reads = || {
            for role in [&pm, &worker, &tester] {
                read(&shop, role);
            }
            assert!(unread(&shop).is_empty());
        };
        let aim_at = |branch: &str| {
            let args = json!({"project_id":shop.project});
            let policy = json!({"t":"req","id":1,"op":"task.policy.get","args":args});
            let mut policy = shop.send(&owner, policy).unwrap()["policy"].clone();
            policy["target"]["branch"] = json!(branch);
            let args = json!({"project_id":shop.project,"policy":policy});
            let policy = json!({"t":"req","id":1,"op":"task.policy.set","args":args});
            shop.send(&owner, policy).unwrap();
        };

        let draft = format!(
            "The step for your work has changed: draft, was usual. {FROM_NOW}\nStrictness draft, set by the person on {day} for the branch try: this place may break and lose its data.\n"
        );
        let moved = json!({"task_id":work["id"],"target":"try"});
        write(&shop, &owner, "task.update", &moved);
        let to_pm = format!("{of_task}{draft}");
        assert_told(&shop, &[(&worker, draft.clone()), (&pm, to_pm)]);
        everybody_reads();

        aim_at("try");
        // The worker has a task, and that one is there already.
        let to_pm = format!("{OF_FOLDER}{draft}");
        assert_told(&shop, &[(&tester, draft), (&pm, to_pm)]);
        everybody_reads();

        std::fs::write(&refs, "refs/heads/main\n").unwrap();
        assert_eq!(shop.places(&owner).len(), 1);
        let usual = format!(
            "The step for your work has changed: usual, was draft. {FROM_NOW}\nStrictness usual, for this project since "
        );
        let told = assert_told(
            &shop,
            &[
                (&worker, usual.clone()),
                (&tester, usual.clone()),
                (&pm, format!("{OF_FOLDER}{usual}")),
            ],
        );
        // It speaks to the PM otherwise than to the lead of a task.
        let to_pm = &told
            .iter()
            .find(|letter| letter.to == id(&pm))
            .unwrap()
            .text;
        assert!(to_pm.contains(&format!("\n\n{of_task}{usual}")), "{to_pm}");
        everybody_reads();

        shop.set(&owner, Value::Null, json!({})).unwrap();
        let away = "The person took the step usual for this project away. The project's own rules count again from now on, also for work you have begun.";
        let both = work["key"].as_str().unwrap();
        let both = format!("For your work without a task, {both}:\n{away}");
        let told = assert_told(
            &shop,
            &[(&worker, away.into()), (&tester, away.into()), (&pm, both)],
        );
        assert!(told.iter().all(|letter| letter.text.ends_with(away)));
        everybody_reads();

        // The project has no step of its own now.
        std::fs::write(&refs, "refs/heads/try\n").unwrap();
        shop.set(&owner, json!("draft"), json!({"branch":"try"}))
            .unwrap();
        assert_eq!(unread(&shop).len(), 3);
        everybody_reads();
        aim_at("main");
        let over = "The step draft does not hold for your work any more. The project's own rules count again from now on, also for work you have begun.";
        let to_pm = format!("{OF_FOLDER}{over}");
        assert_told(&shop, &[(&tester, over.into()), (&pm, to_pm)]);
    });
}

/// Event: the person gives the tasks of a lead to another one.
#[test]
fn the_letter_does_not_go_along_with_a_task() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        shop.set(&owner, json!("usual"), json!({})).unwrap();
        let db = Connection::open(core.database()).unwrap();
        let role = |key: &str, set: &str| running_role(&db, &shop.project, key, set);
        let (pm, lead) = (role("planner", "pm"), role("developer", "lead"));
        let order = task(&shop, &pm, json!({}));
        give(&shop, &pm, &lead, &order, "lead");
        shop.set(&owner, json!("fast"), json!({})).unwrap();
        assert_eq!(unread(&shop).len(), 2);

        let other = role("second", "lead");
        let holder = crate::tasks::caller_holder;
        let args = json!({"project_id":shop.project,"from":holder(&lead),"to":holder(&other)});
        write(&shop, &owner, "task.reassign", &args);
        let mut to: Vec<_> = unread(&shop).into_iter().map(|letter| letter.to).collect();
        to.sort();
        let mut kept = [id(&pm), id(&lead)];
        kept.sort();
        assert_eq!(to, kept);
    });
}

/// Events: the person lets a project go faster while its worker has nothing to do. Before it has read
/// of that, the PM plans a task for the release, where the step is another one, and gives it to the
/// worker. Then the task is dropped.
#[test]
fn an_unread_letter_speaks_only_of_the_work_that_the_role_has_now() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        std::fs::write(core.root.path().join("refs"), "refs/heads/release\n").unwrap();
        let on_release = json!({"branch":"release"});
        shop.set(&owner, json!("fast"), json!({})).unwrap();
        shop.set(&owner, json!("usual"), on_release).unwrap();
        let db = Connection::open(core.database()).unwrap();
        let role = |key: &str, set: &str| running_role(&db, &shop.project, key, set);
        let (pm, worker) = (role("planner", "pm"), role("builder", "worker"));
        shop.set(&owner, json!("draft"), json!({})).unwrap();
        let draft = format!(
            "The person changed how strict to work for this project: draft, was fast. {FROM_NOW}\nStrictness draft, "
        );
        let told = [(&worker, draft.clone()), (&pm, draft.clone())];
        let first = assert_told(&shop, &told);

        let order = task(&shop, &pm, json!({"target":"release"}));
        give(&shop, &pm, &worker, &order, "work");
        let beside_a_task = format!("For your work without a task:\n{draft}");
        let left = assert_told(&shop, &[(&pm, beside_a_task)]);
        assert!(first.iter().any(|letter| letter.id == left[0].id));
        let messages = read(&shop, &worker);
        let [brief] = messages.as_slice() else {
            panic!("{messages:?}")
        };
        assert_eq!(brief["notice"]["event"], "dispatched");
        let text = brief["text"].as_str().unwrap();
        assert!(text.contains("Strictness usual, "), "{text}");

        let dropped = json!({"task_id":order["id"],"outcome":"abandoned","withdraw":true});
        write(&shop, &pm, "task.close", &dropped);
        assert_told(&shop, &[(&pm, draft)]);
    });
}

/// Event: a project has one agent, whose mailbox shows no other notices.
#[test]
fn the_one_agent_of_a_project_reads_the_letter_in_its_mailbox() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let single = Change::SetAgentMode {
            project: &shop.project,
            mode: AdapterAgentMode::Single,
        };
        let store = core.service.store_handle().unwrap();
        store.lock().unwrap().apply(&[single]).unwrap();
        let db = Connection::open(core.database()).unwrap();
        let agent = running_role(&db, &shop.project, "agent", "agent");
        // Nobody has read the project's policy yet.
        shop.set(&Caller::Owner, json!("draft"), json!({})).unwrap();
        assert_eq!(unread_by(&shop), json!([id(&agent)]));

        let messages = read(&shop, &agent);
        let [letter] = messages.as_slice() else {
            panic!("{messages:?}")
        };
        assert_eq!(letter["notice"]["event"], "strictness_changed");
        let begins = format!(
            "The person changed how strict to work for this project: draft. {FROM_NOW}\nStrictness draft, "
        );
        let text = letter["text"].as_str().unwrap();
        assert!(text.starts_with(&begins), "{text}");
        assert!(read(&shop, &agent).is_empty());
        assert_eq!(unread_by(&shop), Value::Null);
    });
}
