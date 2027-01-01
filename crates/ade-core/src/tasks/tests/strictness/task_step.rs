//! The own step of one task (strictness.md 3 and 4): the person sets and clears it, a PM proposes
//! it in the person's words.

use super::*;

fn write(shop: &Shop<'_>, by: &Caller, op: &str, args: &Value) -> Result<Value, TaskFault> {
    let id = Uuid::now_v7();
    shop.send(by, json!({"t":"req","id":1,"op":op,"op_id":id,"args":args}))
}

fn task(shop: &Shop<'_>, more: Value) -> Value {
    task_by(shop, &Caller::Owner, more)
}

fn task_by(shop: &Shop<'_>, by: &Caller, more: Value) -> Value {
    let mut args =
        json!({"project_id":shop.project,"kind":"implementation","title":"Fix the label"});
    for (name, value) in more.as_object().unwrap() {
        args[name] = value.clone();
    }
    write(shop, by, "task.create", &args).unwrap()["task"].clone()
}

fn detail(shop: &Shop<'_>, task: &Value) -> Value {
    let args = json!({"task":{"task_id":task["id"]}});
    let message = json!({"t":"req","id":1,"op":"task.get","args":args});
    shop.send(&Caller::Owner, message).unwrap()["task"].clone()
}

/// The step that counts for the task and where it comes from.
fn counts(shop: &Shop<'_>, task: &Value) -> (Value, Value) {
    let read = detail(shop, task);
    (
        read["strictness"]["step"].clone(),
        read["strictness"]["source"].clone(),
    )
}

/// The step a PM proposes for the task, with what the person said.
fn propose(
    shop: &Shop<'_>,
    by: &Caller,
    task: &Value,
    step: Value,
    why: &str,
) -> Result<Value, TaskFault> {
    let args = json!({"project_id":shop.project,"task_id":task["id"],"step":step,"why":why});
    let message =
        json!({"t":"req","id":1,"op":"strictness.set","op_id":Uuid::now_v7(),"args":args});
    shop.send_as(
        by,
        &crate::tasks::tests::mail::principal(shop.core, by),
        message,
    )
}

fn card(asked: Result<Value, TaskFault>) -> String {
    let asked = asked.unwrap_err();
    assert_eq!(asked.code, ErrorCode::ApprovalRequired, "{asked:?}");
    assert_eq!(asked.details["reasons"], json!(["strictness"]));
    asked.details["approval_id"].as_str().unwrap().to_owned()
}

fn journal_rows(shop: &Shop<'_>, task: &Value) -> i64 {
    let db = Connection::open(shop.core.database()).unwrap();
    db.query_row(
        "SELECT COUNT(*) FROM task_events WHERE task_id = ?1",
        params![task["id"].as_str().unwrap()],
        |row| row.get(0),
    )
    .unwrap()
}

/// Event: a one-line fix in a project at Usual should not wait for a second look.
#[test]
fn the_person_sets_a_task_step_and_takes_it_away() {
    run(async {
        let core = Core::start();
        let mut shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        shop.set(&owner, json!("usual"), json!({})).unwrap();
        let fix = task(&shop, json!({}));
        let on_task = json!({"task_id":fix["id"]});
        assert_eq!(counts(&shop, &fix), (json!("usual"), json!("project")));

        let topics = json!({"topics":["tasks"],"project_id":shop.project});
        result(&shop.owner.request("events.subscribe", topics, None).await);
        let before = journal_rows(&shop, &fix);
        let set = shop.set(&owner, json!("fast"), on_task.clone()).unwrap();
        assert_eq!(set["strictness"]["step"], "fast");
        assert_eq!(set["strictness"]["by"], json!({"kind":"owner"}));
        let updated = shop.owner.read().await;
        assert_eq!(updated["name"], "task.updated");
        assert_eq!(
            updated["data"]["event"]["data"]["fields"],
            json!(["strictness"])
        );
        assert_eq!(shop.owner.read().await["name"], "strictness.updated");
        assert_eq!(counts(&shop, &fix), (json!("fast"), json!("task")));
        assert_eq!(journal_rows(&shop, &fix), before + 1);

        // The same choice again writes nothing.
        shop.set(&owner, json!("fast"), on_task.clone()).unwrap();
        assert_eq!(journal_rows(&shop, &fix), before + 1);

        // Taken away, the task inherits again, also where that is the same step.
        shop.set(&owner, json!("usual"), on_task.clone()).unwrap();
        let cleared = shop.set(&owner, Value::Null, on_task).unwrap();
        assert_eq!(cleared["strictness"], Value::Null);
        assert_eq!(counts(&shop, &fix), (json!("usual"), json!("project")));
        assert_eq!(journal_rows(&shop, &fix), before + 3);
    });
}

#[test]
fn a_task_step_is_refused_for_the_wrong_task_the_wrong_caller_and_the_wrong_step() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        shop.set(&owner, json!("usual"), json!({})).unwrap();
        let fix = task(&shop, json!({}));
        let on_task = json!({"task_id":fix["id"]});
        let db = Connection::open(core.database()).unwrap();
        let lead = running_role(&db, &shop.project, "developer", "lead");
        let worker = running_role(&db, &shop.project, "builder", "worker");

        // Another project's task.
        let other = core.seed_project("other");
        let args = json!({"project_id":other,"task_id":fix["id"],"step":"fast"});
        let wrong = write(&shop, &owner, "strictness.set", &args).unwrap_err();
        assert_eq!(wrong.details["pointer"], "/args/task_id");
        // A task takes a step by its name. A task and a branch at once do not pass the schema.
        let values =
            json!({"tests":"none","review":"session","rounds":3,"care":"look","ci":"skip"});
        let own = json!({"task_id":fix["id"],"own":values});
        let own = shop.set(&owner, json!("own"), own).unwrap_err();
        assert_eq!(own.details["pointer"], "/args/step");
        // The project has one maker, so a step that needs two is not to be had.
        let lost = shop.set(&owner, json!("careful"), on_task.clone());
        assert_eq!(lost.unwrap_err().details["reason"], "one_maker");
        // Nobody but the person sets it, and only a PM proposes.
        for role in [&lead, &worker] {
            let denied = propose(&shop, role, &fix, json!("fast"), "Go faster.").unwrap_err();
            assert_eq!(denied.code, ErrorCode::PermissionDenied, "{denied:?}");
            assert_eq!(denied.details["reason"], "owner_only");
        }
        assert_eq!(counts(&shop, &fix), (json!("usual"), json!("project")));

        // A closed task keeps what it had.
        let close = json!({"task_id":fix["id"],"outcome":"abandoned"});
        write(&shop, &owner, "task.close", &close).unwrap();
        let closed = shop.set(&owner, json!("fast"), on_task).unwrap_err();
        assert_eq!(closed.details["outcome"], "abandoned", "{closed:?}");
        assert!(detail(&shop, &fix).get("strictness_picker").is_none());
        assert_eq!(counts(&shop, &fix), (json!("usual"), json!("project")));
    });
}

/// Event: the person tells the PM in the chat that one task may go fast, then thinks again.
#[test]
fn one_press_sets_the_task_step_that_a_pm_proposes() {
    run(async {
        let core = Core::start();
        let mut shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        shop.set(&owner, json!("usual"), json!({})).unwrap();
        let fix = task(&shop, json!({}));
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &shop.project, "planner", "pm");

        let mute = propose(&shop, &pm, &fix, json!("fast"), " ").unwrap_err();
        assert_eq!(mute.details["pointer"], "/args/why");
        // A step the project cannot hold opens no card.
        let lost = propose(&shop, &pm, &fix, json!("careful"), "Be careful.").unwrap_err();
        assert_eq!(lost.details["reason"], "one_maker");
        // The stored choice asks nobody.
        let held = propose(&shop, &pm, &fix, Value::Null, "As the project.").unwrap();
        assert_eq!(held["strictness"], Value::Null);

        let words = "This one may go fast.";
        let first = card(propose(&shop, &pm, &fix, json!("draft"), "Just do it."));
        assert_eq!(
            card(propose(&shop, &pm, &fix, json!("draft"), "Just do it.")),
            first
        );
        // A newer proposal for the task takes the place of the older one.
        let second = card(propose(&shop, &pm, &fix, json!("fast"), words));
        assert_eq!(
            shop.answer(&first, "approve").unwrap_err().code,
            ErrorCode::Conflict
        );
        assert_eq!(counts(&shop, &fix), (json!("usual"), json!("project")));

        let topics = json!({"topics":["tasks"],"project_id":shop.project});
        result(&shop.owner.request("events.subscribe", topics, None).await);
        let pressed = shop.answer(&second, "approve").unwrap();
        assert_eq!(pressed["state"], "used");
        assert_eq!(pressed["subject"]["text"], words);
        assert_eq!(
            pressed["subject"]["terms"]["strictness"],
            json!({
                "branch":"main","from":null,"before":"usual","step":"fast","after":"fast",
                "task":{
                    "task_id":fix["id"],"key":fix["key"],
                    "before_source":"project","after_source":"task",
                    "checks":{"mode":"all"},"destination_checks":{"mode":"all"},
                },
            })
        );
        assert_eq!(shop.owner.read().await["name"], "task.updated");
        assert_eq!(shop.owner.read().await["name"], "strictness.updated");
        assert_eq!(counts(&shop, &fix), (json!("fast"), json!("task")));
        assert_eq!(
            detail(&shop, &fix)["strictness"]["by"],
            json!({"kind":"owner"})
        );
        // The command comes again and reads the result.
        let again = propose(&shop, &pm, &fix, json!("fast"), words).unwrap();
        assert_eq!(again["strictness"]["step"], "fast");
    });
}

/// The PM's command for the task under the operation id it was first sent with.
fn propose_under(
    shop: &Shop<'_>,
    by: &Caller,
    task: &Value,
    step: Value,
    why: &str,
    op: Uuid,
) -> Result<Value, TaskFault> {
    let args = json!({"project_id":shop.project,"task_id":task["id"],"step":step,"why":why});
    let message = json!({"t":"req","id":1,"op":"strictness.set","op_id":op,"args":args});
    shop.send_as(
        by,
        &crate::tasks::tests::mail::principal(shop.core, by),
        message,
    )
}

/// The cards of the project that wait for the person.
fn waiting(shop: &Shop<'_>) -> usize {
    let args = serde_json::from_value(json!({"project_id":shop.project})).unwrap();
    let service = &shop.core.service;
    let listed = json!(service.approvals.list(service, &args).unwrap());
    let cards = listed["approvals"].as_array().unwrap();
    cards
        .iter()
        .filter(|card| card["state"] == "pending")
        .count()
}

/// Event: the PM's command gives up waiting for the card, the person presses Yes a minute later,
/// and the PM's client sends the very same command again, under the operation id it had. The press
/// wrote no receipt for it (strictness.md 4), so the repeat has to find the step held.
#[test]
fn the_same_command_after_the_yes_reads_the_step_and_asks_nobody() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        shop.set(&owner, json!("usual"), json!({})).unwrap();
        let fix = task(&shop, json!({}));
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &shop.project, "planner", "pm");
        let op = Uuid::now_v7();
        let words = "This one may go fast.";

        let asked = card(propose_under(&shop, &pm, &fix, json!("fast"), words, op));
        assert_eq!(waiting(&shop), 1);
        let before = journal_rows(&shop, &fix);
        assert_eq!(shop.answer(&asked, "approve").unwrap()["state"], "used");
        assert_eq!(journal_rows(&shop, &fix), before + 1);
        assert_eq!(waiting(&shop), 0);

        let again = propose_under(&shop, &pm, &fix, json!("fast"), words, op).unwrap();
        assert_eq!(again["strictness"]["step"], "fast");
        assert_eq!(again["strictness"]["by"], json!({"kind":"owner"}));
        assert_eq!(counts(&shop, &fix), (json!("fast"), json!("task")));
        assert_eq!(journal_rows(&shop, &fix), before + 1);
        assert_eq!(waiting(&shop), 0);
    });
}

/// Event: while the card waits, the person changes the project's step themselves.
#[test]
fn a_press_on_a_card_whose_terms_changed_writes_no_task_step() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        shop.set(&owner, json!("usual"), json!({})).unwrap();
        let fix = task(&shop, json!({}));
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &shop.project, "planner", "pm");
        let asked = card(propose(&shop, &pm, &fix, json!("fast"), "Fast."));
        // What the task inherits is another step now, so the card says something else.
        shop.set(&owner, json!("draft"), json!({})).unwrap();
        let refused = shop.answer(&asked, "approve").unwrap_err();
        assert_eq!(refused.code, ErrorCode::ApprovalInvalid);
        assert_eq!(refused.details["reason"], "terms_changed");
        assert_eq!(counts(&shop, &fix), (json!("draft"), json!("project")));

        // A task that was closed meanwhile.
        let asked = card(propose(&shop, &pm, &fix, json!("fast"), "Fast."));
        let close = json!({"task_id":fix["id"],"outcome":"abandoned"});
        write(&shop, &owner, "task.close", &close).unwrap();
        let refused = shop.answer(&asked, "approve").unwrap_err();
        assert_eq!(refused.details["reason"], "terms_changed");
    });
}

/// Event: a PM proposes Fast for a task that one role builds and another helps with, while a
/// third works next to them. Each holder that goes by the step hears of it once, after the yes.
#[test]
fn the_holders_of_the_task_and_of_its_part_hear_of_the_new_step_once() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        shop.set(&owner, json!("usual"), json!({})).unwrap();
        let db = Connection::open(core.database()).unwrap();
        let role = |key: &str, set: &str| running_role(&db, &shop.project, key, set);
        let pm = role("planner", "pm");
        let builder = role("builder", "worker");
        let helper = role("helper", "worker");
        let neighbour = role("tester", "worker");
        // The PM plans all three, so it is told of the two that change as well.
        let research = |more: Value| {
            let mut args = json!({"kind":"research"});
            for (name, value) in more.as_object().unwrap() {
                args[name] = value.clone();
            }
            task_by(&shop, &pm, args)
        };
        let fix = research(json!({}));
        let part = research(json!({"parent_id":fix["id"]}));
        let other = research(json!({}));
        for (to, given) in [(&builder, &fix), (&helper, &part), (&neighbour, &other)] {
            let to = crate::tasks::caller_holder(to);
            let args = json!({"task_id":given["id"],"to":to,"purpose":"work"});
            write(&shop, &pm, "task.dispatch", &args).unwrap();
        }
        let letters = || {
            let db = Connection::open(shop.core.database()).unwrap();
            let mut read = db
                .prepare(
                    "SELECT to_role_id, text FROM messages WHERE state = 'queued'
                     AND json_extract(notice, '$.event') = 'strictness_changed' ORDER BY id",
                )
                .unwrap();
            let rows = read.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            });
            rows.unwrap().map(Result::unwrap).collect::<Vec<_>>()
        };
        let id = |role: &Caller| match role {
            Caller::Role { role_id, .. } => role_id.clone(),
            _ => unreachable!("a role"),
        };

        let asked = card(propose(
            &shop,
            &pm,
            &fix,
            json!("fast"),
            "This one may go fast.",
        ));
        assert!(letters().is_empty(), "nothing is said while the card waits");
        shop.answer(&asked, "approve").unwrap();
        let told = letters();
        assert_eq!(told.len(), 3, "{told:#?}");
        for holder in [&builder, &helper] {
            let (_, text) = told
                .iter()
                .find(|(to, _)| *to == id(holder))
                .expect("a letter to this holder");
            assert!(
                text.starts_with("The step for your work has changed: fast, was usual."),
                "{text}"
            );
        }
        let (_, text) = told
            .iter()
            .find(|(to, _)| *to == id(&pm))
            .expect("a letter to the PM");
        assert!(text.contains("fast, was usual."), "{text}");
        for key in [&fix["key"], &part["key"]] {
            assert!(text.contains(key.as_str().unwrap()), "{text}");
        }
        assert!(!text.contains(other["key"].as_str().unwrap()), "{text}");
        assert!(told.iter().all(|(to, _)| *to != id(&neighbour)));
    });
}

/// Event: `main` waits for the project's checks, and the task at Fast is merged there.
#[test]
fn the_picker_lists_what_each_choice_gives_the_task() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        shop.set(&owner, json!("usual"), json!({})).unwrap();
        let fix = task(&shop, json!({}));
        let picker = detail(&shop, &fix)["strictness_picker"].clone();
        assert_eq!(picker["destination"], "main");
        let choices = picker["choices"].as_array().unwrap();
        let steps: Vec<_> = choices
            .iter()
            .map(|choice| choice["step"].clone())
            .collect();
        assert_eq!(
            steps,
            [
                Value::Null,
                json!("draft"),
                json!("fast"),
                json!("usual"),
                json!("careful"),
                json!("maximum")
            ]
        );
        // Inheritance names the project's step, and a step of the task itself its own.
        assert_eq!(choices[0]["counts"], "usual");
        assert_eq!(choices[0]["source"], "project");
        assert_eq!(choices[2]["source"], "task");
        assert_eq!(choices[2]["rounds"], 1);
        assert_eq!(choices[3]["rounds"], 2);
        // One maker: the two steps that need another are not to be had.
        for (choice, lost) in choices.iter().zip([false, false, false, false, true, true]) {
            assert_eq!(choice.get("unavailable").is_some(), lost, "{choice}");
        }
    });
}

/// What the branch the task is merged into adds to the merge checks of the task. None: nothing.
fn adds(shop: &Shop<'_>, task: &Value) -> Option<Value> {
    detail(shop, task).get("destination_checks").cloned()
}

/// Event: `main` waits for every check of a commit, `try` is a trial at Draft, and a small fix for
/// `main` is set to Fast, split, and moved to the trial and back.
#[test]
fn a_loose_task_step_keeps_the_checks_of_the_branch_it_goes_to() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        std::fs::write(core.root.path().join("refs"), "refs/heads/try\n").unwrap();
        let fix = task(&shop, json!({}));
        shop.set(&owner, json!("usual"), json!({})).unwrap();
        shop.set(&owner, json!("draft"), json!({"branch":"try"}))
            .unwrap();
        let all = json!({"mode":"all"});
        Connection::open(core.database())
            .unwrap()
            .execute(
                "UPDATE projects SET task_policy = json_set(task_policy, '$.ci', json(?2))
                 WHERE id = ?1",
                params![shop.project, all.to_string()],
            )
            .unwrap();
        // The project's own step asks for the checks itself, so the branch adds nothing.
        assert_eq!(adds(&shop, &fix), None);

        shop.set(&owner, json!("fast"), json!({"task_id":fix["id"]}))
            .unwrap();
        assert_eq!(counts(&shop, &fix), (json!("fast"), json!("task")));
        assert_eq!(adds(&shop, &fix), Some(all.clone()));
        // The list says the same as the page.
        let args = json!({"project_id":shop.project});
        let listed = shop
            .send(
                &owner,
                json!({"t":"req","id":1,"op":"task.list","args":args}),
            )
            .unwrap();
        let row = listed["tasks"].as_array().unwrap().iter();
        let row = row.clone().find(|row| row["id"] == fix["id"]).unwrap();
        assert_eq!(row["strictness"]["source"], "task");
        assert_eq!(row["destination_checks"], all);

        // Each choice says what the merge would wait for, and what of it is the branch's.
        let picker = detail(&shop, &fix)["strictness_picker"].clone();
        assert_eq!(picker["destination"], "main");
        let choices = picker["choices"].as_array().unwrap();
        for (choice, of_branch) in choices.iter().zip([false, true, true, false, false, false]) {
            assert_eq!(choice["checks"], all, "{choice}");
            let added = choice.get("destination_checks");
            assert_eq!(added, of_branch.then_some(&all), "{choice}");
        }

        // A part without a step of its own takes the task's, and the checks of `main` with it.
        let part = task(&shop, json!({"parent_id":fix["id"]}));
        assert_eq!(counts(&shop, &part), (json!("fast"), json!("parent")));
        assert_eq!(adds(&shop, &part), Some(all.clone()));
        // The person's own choice for the part counts, and `main` still asks.
        shop.set(&owner, json!("draft"), json!({"task_id":part["id"]}))
            .unwrap();
        assert_eq!(counts(&shop, &part), (json!("draft"), json!("task")));
        assert_eq!(adds(&shop, &part), Some(all.clone()));

        // Moved to the trial, which is loose itself, and back.
        let aim = |target: &str| {
            let args = json!({"task_id":fix["id"],"target":target});
            write(&shop, &owner, "task.update", &args).unwrap();
        };
        aim("try");
        assert_eq!(adds(&shop, &fix), None);
        assert_eq!(adds(&shop, &part), None);
        assert_eq!(
            detail(&shop, &fix)["strictness_picker"]["destination"],
            "try"
        );
        aim("main");
        assert_eq!(adds(&shop, &fix), Some(all.clone()));
        assert_eq!(adds(&shop, &part), Some(all));
    });
}

/// Event: the PM proposes Fast for a piece of research in a project whose `main` waits for every
/// check. The card says what stays, and the worker that gets the task next reads the new step.
#[test]
fn the_card_names_the_checks_that_stay_and_the_next_brief_the_step() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &shop.project, "planner", "pm");
        let worker = running_role(&db, &shop.project, "builder", "worker");
        let look = task_by(&shop, &pm, json!({"kind":"research"}));
        shop.set(&owner, json!("usual"), json!({})).unwrap();
        let all = json!({"mode":"all"});
        db.execute(
            "UPDATE projects SET task_policy = json_set(task_policy, '$.ci', json(?2))
             WHERE id = ?1",
            params![shop.project, all.to_string()],
        )
        .unwrap();

        let asked = card(propose(&shop, &pm, &look, json!("fast"), "Fast is fine."));
        let pressed = shop.answer(&asked, "approve").unwrap();
        assert_eq!(
            pressed["subject"]["terms"]["strictness"],
            json!({
                "branch":"main","from":null,"before":"usual","step":"fast","after":"fast",
                "task":{
                    "task_id":look["id"],"key":look["key"],
                    "before_source":"project","after_source":"task",
                    "checks":all,"destination_checks":all,
                },
            })
        );

        let to = crate::tasks::caller_holder(&worker);
        let args = json!({"task_id":look["id"],"to":to,"purpose":"work"});
        let given = write(&shop, &pm, "task.dispatch", &args).unwrap();
        let brief: String = db
            .query_row(
                "SELECT text FROM messages WHERE json_extract(notice, '$.assignment_id') = ?1",
                [given["assignment_id"].as_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        let read = detail(&shop, &look);
        let day = &read["strictness"]["at"].as_str().unwrap()[..10];
        let step = format!("\nStrictness fast, set by the person on {day} for this task");
        assert!(brief.contains(&step), "{brief}");
        assert!(
            brief.contains("The merge waits for CI on its commit."),
            "{brief}"
        );
    });
}

/// Event: the PM proposes Careful while the project has accounts of two makers, and the person
/// removes one of them from the project before answering, then puts it back.
#[test]
fn a_press_waits_while_the_project_has_lost_its_second_maker() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        let second = "0198c000-0000-7000-8000-0000000000c2";
        shop.account("0198c000-0000-7000-8000-0000000000c1", "claude_code", 0);
        shop.account(second, "codex", 1);
        shop.set(&owner, json!("usual"), json!({})).unwrap();
        let fix = task(&shop, json!({}));
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &shop.project, "planner", "pm");
        let lost = |shop: &Shop<'_>| {
            let picker = detail(shop, &fix)["strictness_picker"].clone();
            picker["choices"][4].get("unavailable").cloned()
        };
        assert_eq!(lost(&shop), None);
        let asked = card(propose(&shop, &pm, &fix, json!("careful"), "Be careful."));

        db.execute(
            "DELETE FROM project_accounts WHERE project_id = ?1 AND account_id = ?2",
            params![shop.project, second],
        )
        .unwrap();
        assert_eq!(lost(&shop), Some(json!("one_maker")));
        let refused = shop.answer(&asked, "approve").unwrap_err();
        assert_eq!(refused.code, ErrorCode::Conflict, "{refused:?}");
        assert_eq!(refused.details["reason"], "one_maker");
        assert_eq!(counts(&shop, &fix), (json!("usual"), json!("project")));

        // The card is still there for the day the maker is back.
        db.execute(
            "INSERT INTO project_accounts (project_id, account_id, position) VALUES (?1, ?2, 1)",
            params![shop.project, second],
        )
        .unwrap();
        assert_eq!(lost(&shop), None);
        let pressed = shop.answer(&asked, "approve").unwrap();
        assert_eq!(pressed["state"], "used");
        assert_eq!(counts(&shop, &fix), (json!("careful"), json!("task")));
    });
}
