//! What a return left out and the person's own words (strictness.md 5 and 6), with no step chosen.

use super::*;
use crate::{
    tasks::{TaskFault, caller_holder},
    wire::common::Principal,
};

struct Team<'a> {
    core: &'a Core,
    principal: Principal,
    db: Connection,
    project: String,
    pm: Caller,
    lead: Caller,
    worker: Caller,
    _owner: Client,
}

impl<'a> Team<'a> {
    async fn new(core: &'a Core) -> Self {
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        let project = core.seed_project("shop");
        let db = Connection::open(core.database()).unwrap();
        Self {
            core,
            principal: serde_json::from_value(owner.welcome["principal"].clone()).unwrap(),
            pm: running_role(&db, &project, "planner", "pm"),
            lead: running_role(&db, &project, "developer", "lead"),
            worker: running_role(&db, &project, "builder", "worker"),
            db,
            project,
            _owner: owner,
        }
    }

    /// Over a connection that has the feature `not_done`.
    fn request(
        &self,
        caller: &Caller,
        op: &str,
        args: Value,
        op_id: Uuid,
    ) -> Result<JsonObject, TaskFault> {
        self.core.service.dispatch_task_on(
            caller,
            &self.principal,
            json!({"t":"req","id":1,"op":op,"op_id":op_id,"args":args}),
            true,
        )
    }

    fn call(&self, caller: &Caller, op: &str, args: Value) -> Result<JsonObject, TaskFault> {
        self.request(caller, op, args, Uuid::now_v7())
    }

    fn task(&self, by: &Caller, more: Value) -> String {
        let mut args = json!({"project_id":self.project,"kind":"research","title":"Search"});
        for (name, value) in more.as_object().unwrap() {
            args[name] = value.clone();
        }
        let created = self.call(by, "task.create", args).unwrap();
        created["task"]["id"].as_str().unwrap().into()
    }

    /// Gives the task on and returns the brief.
    fn dispatch(&self, by: &Caller, to: &Caller, task: &str, purpose: &str, note: &str) -> String {
        let mut args = json!({"task_id":task,"to":caller_holder(to),"purpose":purpose});
        if !note.is_empty() {
            args["note"] = json!(note);
        }
        let given = self.call(by, "task.dispatch", args).unwrap();
        self.db
            .query_row(
                "SELECT text FROM messages WHERE json_extract(notice, '$.assignment_id') = ?1",
                [given["assignment_id"].as_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap()
    }

    /// A ready return, and what the task holds after it.
    fn ready(&self, by: &Caller, task: &str, left_out: &[&str]) -> Value {
        let returned = self
            .call(
                by,
                "task.return",
                json!({"task_id":task,"result":"ready","summary":"Done","report":"Report",
                    "not_done":left_out}),
            )
            .unwrap();
        returned["task"]["not_done"].clone()
    }

    /// The keys of the tasks with something the person has not seen.
    fn listed(&self) -> Vec<Value> {
        let args = json!({"project_id":self.project,"state":"all","not_done":true});
        let page = self
            .core
            .service
            .dispatch_task_on(
                &Caller::Owner,
                &self.principal,
                // A read has no op_id.
                json!({"t":"req","id":1,"op":"task.list","args":args}),
                true,
            )
            .unwrap();
        let tasks = page["tasks"].as_array().unwrap();
        tasks.iter().map(|task| task["key"].clone()).collect()
    }

    fn rows(&self) -> [i64; 4] {
        [
            "task_events",
            "messages",
            "task_assignments",
            "task_reports",
        ]
        .map(|table| {
            self.db
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap()
        })
    }
}

#[test]
fn a_ready_return_without_an_answer_is_refused_before_anything_is_written() {
    run(async {
        let core = Core::start();
        let team = Team::new(&core).await;
        let task = team.task(&team.pm, json!({}));
        team.dispatch(&team.pm, &team.worker, &task, "work", "");
        let before = team.rows();
        let op_id = Uuid::now_v7();
        let mut args =
            json!({"task_id":task,"result":"ready","summary":"Done","report":"The report"});
        let refused = team
            .request(&team.worker, "task.return", args.clone(), op_id)
            .unwrap_err();
        assert_eq!(refused.code, ErrorCode::InvalidArgument);
        assert_eq!(refused.details["pointer"], "/args/not_done");
        assert_eq!(team.rows(), before);

        // The same command with the answer goes through, and the hand-in begins with it.
        args["not_done"] = json!(["Export: no time", "Filter: needs the index"]);
        let returned = team
            .request(&team.worker, "task.return", args.clone(), op_id)
            .unwrap();
        assert_eq!(returned["task"]["not_done"]["items"], args["not_done"]);
        let notice: String = team
            .db
            .query_row(
                "SELECT text FROM messages WHERE json_extract(notice, '$.event') = 'hand_in'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(
            notice.starts_with(
                "Not done: Export: no time\nNot done: Filter: needs the index\nSHOP-1: Done"
            ),
            "{notice}"
        );

        // Work that stopped has nothing to answer.
        team.dispatch(&team.pm, &team.worker, &task, "work", "");
        let mut stopped = json!({"task_id":task,"result":"blocked","summary":"No access"});
        stopped["not_done"] = json!([]);
        let refused = team
            .call(&team.worker, "task.return", stopped.clone())
            .unwrap_err();
        assert_eq!(refused.details["pointer"], "/args/not_done");
        stopped.as_object_mut().unwrap().remove("not_done");
        team.call(&team.worker, "task.return", stopped).unwrap();
    });
}

#[test]
fn an_older_client_returns_as_before_and_is_shown_as_not_having_said() {
    run(async {
        let core = Core::start();
        let team = Team::new(&core).await;
        let older = |task: &str| {
            let returned = core
                .service
                .dispatch_task_as(
                    &team.worker,
                    &team.principal,
                    json!({"t":"req","id":1,"op":"task.return","op_id":Uuid::now_v7(),"args":
                        {"task_id":task,"result":"ready","summary":"Done","report":"Report"}}),
                )
                .unwrap();
            returned["task"]["not_done"].clone()
        };
        let task = team.task(&team.pm, json!({}));
        team.dispatch(&team.pm, &team.worker, &task, "work", "");
        let silent = older(&task);
        assert!(silent.is_object() && silent["items"].is_null(), "{silent}");
        assert_eq!(team.listed(), Vec::<Value>::new());

        // Its silence does not say that a part which was missing is there now.
        team.dispatch(&team.pm, &team.worker, &task, "work", "");
        team.ready(&team.worker, &task, &["Export: no time"]);
        team.dispatch(&team.pm, &team.worker, &task, "work", "");
        assert_eq!(older(&task)["items"], json!(["Export: no time"]));
    });
}

#[test]
fn a_lead_adds_to_what_the_work_left_out_and_takes_nothing_away() {
    run(async {
        let core = Core::start();
        let team = Team::new(&core).await;
        let task = team.task(&team.pm, json!({}));
        let to_lead = || team.dispatch(&team.pm, &team.lead, &task, "lead", "");
        let to_worker = || team.dispatch(&team.lead, &team.worker, &task, "work", "");

        to_lead();
        to_worker();
        let work = team.ready(&team.worker, &task, &["Export: no time"]);
        assert_eq!(work["items"], json!(["Export: no time"]));
        assert_eq!(team.ready(&team.lead, &task, &[]), work);

        to_lead();
        let both = team.ready(&team.lead, &task, &["Export: no time", "Docs: later"]);
        assert_eq!(both["items"], json!(["Export: no time", "Docs: later"]));

        to_lead();
        to_worker();
        assert_eq!(
            team.ready(&team.worker, &task, &[])["items"],
            json!([]),
            "the next work says that all is there"
        );
        assert_eq!(team.listed(), Vec::<Value>::new());
    });
}

#[test]
fn what_was_left_out_stays_listed_after_the_close_until_the_person_has_seen_it() {
    run(async {
        let core = Core::start();
        let team = Team::new(&core).await;
        let task = team.task(&team.pm, json!({}));
        let work = |left_out: &[&str]| {
            team.dispatch(&team.pm, &team.worker, &task, "work", "");
            team.ready(&team.worker, &task, left_out)
        };
        let left = work(&["Export: no time"]);
        assert_eq!(team.listed(), ["SHOP-1"]);
        team.call(
            &team.pm,
            "task.close",
            json!({"task_id":task,"outcome":"abandoned"}),
        )
        .unwrap();
        assert_eq!(team.listed(), ["SHOP-1"]);

        let args = json!({"task_id":task,"at":left["at"]});
        let seen = |by: &Caller| team.call(by, "task.not_done.seen", args.clone());
        for role in [&team.pm, &team.worker] {
            let refused = seen(role).unwrap_err();
            assert_eq!(refused.code, ErrorCode::PermissionDenied);
        }
        assert_eq!(team.listed(), ["SHOP-1"]);
        seen(&Caller::Owner).unwrap();
        assert_eq!(team.listed(), Vec::<Value>::new());
        // The phone and the window press the same row.
        let before = team.rows();
        seen(&Caller::Owner).unwrap();
        assert_eq!(team.rows(), before);

        // Only what is new to the person comes back.
        team.call(
            &team.pm,
            "task.reopen",
            json!({"task_id":task,"why":"The export is needed"}),
        )
        .unwrap();
        work(&["Export: no time"]);
        assert_eq!(team.listed(), Vec::<Value>::new());
        work(&["Export: no time", "Filter: no index"]);
        assert_eq!(team.listed(), ["SHOP-1"]);
    });
}

/// Event: the row stands open while the worker hands in again, and the person presses under the
/// list they have read.
#[test]
fn a_press_marks_only_the_list_that_was_on_the_screen() {
    run(async {
        let core = Core::start();
        let team = Team::new(&core).await;
        let task = team.task(&team.pm, json!({}));
        let work = |left_out: &[&str]| {
            team.dispatch(&team.pm, &team.worker, &task, "work", "");
            team.ready(&team.worker, &task, left_out)
        };
        let press = |list: &Value| {
            let args = json!({"task_id":task,"at":list["at"]});
            let pressed = team.call(&Caller::Owner, "task.not_done.seen", args);
            pressed.unwrap()["task"]["not_done"].clone()
        };
        let read = work(&["Export: no time"]);
        // The lists are told apart by the millisecond of their return.
        std::thread::sleep(std::time::Duration::from_millis(2));
        let newer = work(&["Export: no time", "Filter: no index"]);

        let before = team.rows();
        assert_eq!(press(&read), newer, "it answers with the list to show");
        assert_eq!(team.rows(), before);
        assert_eq!(team.listed(), ["SHOP-1"]);
        assert!(press(&newer)["seen_at"].is_string());
        assert_eq!(team.listed(), Vec::<Value>::new());
    });
}

#[test]
fn a_part_of_an_order_has_the_words_of_the_whole_one() {
    run(async {
        let core = Core::start();
        let team = Team::new(&core).await;
        let reviewer = running_role(&team.db, &team.project, "reader", "reviewer");
        let order = team.task(
            &team.pm,
            json!({"words":[{"text":"A search with a filter and an export.",
                "said_at":"2026-01-05T10:00:00.000Z"}]}),
        );
        team.dispatch(&team.pm, &team.lead, &order, "lead", "");
        let part = team.task(
            &team.lead,
            json!({"parent_id":order,"words":[
                {"text":"The filter by date too.","said_at":"2026-01-05T11:00:00.000Z"},
                {"text":"A search with a filter and an export.",
                    "said_at":"2026-01-05T10:00:00.000Z"}]}),
        );
        let brief = team.dispatch(&team.lead, &team.worker, &part, "work", "Only the filter.");
        assert!(
            brief.contains(
                "\nThe person's own words, for the whole order this task is a part of: \
                 \"A search with a filter and an export.\"\n\"The filter by date too.\"\n\
                 Where the task is narrower than these words, follow the words for your part and \
                 say so.\nOnly the filter.\nDo all that was asked"
            ),
            "{brief}"
        );
        assert!(
            brief.contains(
                "--report <file> --all-done, or --not-done \"<what>: <why>\" for each thing left \
                 out\n"
            ),
            "{brief}"
        );
        team.ready(&team.worker, &part, &["Export: not in this part"]);
        let review = team.dispatch(&team.lead, &reviewer, &part, "review", "");
        assert!(
            review.contains("Compare the change with the person's words."),
            "{review}"
        );
    });
}

#[test]
fn a_brief_keeps_the_first_and_the_newest_of_too_many_words() {
    run(async {
        let core = Core::start();
        let team = Team::new(&core).await;
        let said = |name: &str| json!({"text":format!("{name} {}", "x".repeat(4_990))});
        let task = team.task(
            &team.pm,
            json!({"words":[said("first"), said("second"), said("third")]}),
        );
        let brief = team.dispatch(&team.pm, &team.worker, &task, "work", "");
        assert!(
            brief.contains("The person's own words: \"first x"),
            "{brief}"
        );
        assert!(
            brief.contains("\n(1 more, said after these: ade task show SHOP-1)\n\"third x"),
            "{brief}"
        );
        assert!(!brief.contains("second"), "{brief}");
    });
}
