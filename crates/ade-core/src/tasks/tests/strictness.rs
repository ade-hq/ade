//! The steps that the person sets for a project and its branches (strictness.md 2 to 4).

use super::*;
use crate::{
    tasks::TaskFault,
    wire::{accounts::AccountSignIn, common::Principal},
};

mod briefs;
mod changed;
mod task_step;

struct Shop<'a> {
    core: &'a Core,
    principal: Principal,
    project: String,
    owner: Client,
}

impl<'a> Shop<'a> {
    async fn new(core: &'a Core) -> Self {
        let mut owner = core.owner(&FEATURES).await;
        owner.ready().await;
        Self {
            core,
            principal: serde_json::from_value(owner.welcome["principal"].clone()).unwrap(),
            project: core.seed_project("shop"),
            owner,
        }
    }

    fn send(&self, caller: &Caller, message: Value) -> Result<Value, TaskFault> {
        self.send_as(caller, &self.principal, message)
    }

    fn send_as(
        &self,
        caller: &Caller,
        principal: &Principal,
        message: Value,
    ) -> Result<Value, TaskFault> {
        let service = &self.core.service;
        service
            .dispatch_task_on(caller, principal, message, true)
            .map(Value::Object)
    }

    /// An account of the project that a check can read, unlike one that is only counted.
    fn account(&self, id: &str, client: &str, position: i64) {
        add_account(&self.core.database(), &self.project, id, client, position);
        let sign_in = json!(AccountSignIn::default()).to_string();
        Connection::open(self.core.database())
            .unwrap()
            .execute(
                "UPDATE accounts SET sign_in = ?1 WHERE id = ?2",
                params![sign_in, id],
            )
            .unwrap();
    }

    /// The step a role proposes for `try`, with what the person said.
    fn propose(&self, by: &Caller, step: Value, why: &str) -> Result<Value, TaskFault> {
        let args = json!({"project_id":self.project,"branch":"try","step":step,"why":why});
        let message =
            json!({"t":"req","id":1,"op":"strictness.set","op_id":Uuid::now_v7(),"args":args});
        self.send_as(by, &super::mail::principal(self.core, by), message)
    }

    /// The person's press on a card.
    fn answer(&self, card: &str, decision: &str) -> Result<Value, TaskFault> {
        let args = json!({"approval_id":card,"decision":decision});
        let args = serde_json::from_value(args).unwrap();
        let service = &self.core.service;
        let answered = service.approvals.decide(service, &self.principal, &args)?;
        Ok(json!(answered)["approval"].clone())
    }

    /// Sets the step of the project, or of the branch that `more` names.
    fn set(&self, caller: &Caller, step: Value, more: Value) -> Result<Value, TaskFault> {
        let mut args = json!({"project_id":self.project,"step":step});
        for (name, value) in more.as_object().unwrap() {
            args[name] = value.clone();
        }
        let id = Uuid::now_v7();
        self.send(
            caller,
            json!({"t":"req","id":1,"op":"strictness.set","op_id":id,"args":args}),
        )
    }

    /// The places that hold a step, with its name and whether a second maker is missing.
    fn places(&self, caller: &Caller) -> Vec<(Value, String, bool)> {
        let args = json!({"project_id":self.project});
        let held = self
            .send(
                caller,
                json!({"t":"req","id":1,"op":"strictness.get","args":args}),
            )
            .unwrap();
        let places = held["places"].as_array().unwrap().iter();
        places
            .map(|place| {
                assert_eq!(place["strictness"]["by"], json!({"kind":"owner"}));
                (
                    place["branch"].clone(),
                    place["strictness"]["step"].as_str().unwrap().into(),
                    place["one_maker"].as_bool().unwrap(),
                )
            })
            .collect()
    }
}

#[test]
fn the_person_sets_a_step_and_takes_it_away() {
    run(async {
        let core = Core::start();
        let mut shop = Shop::new(&core).await;
        let created = shop.owner.create(&shop.project, None).await;
        let task = result(&created)["task"]["id"].clone();
        let topics = json!({"topics":["tasks"],"project_id":shop.project});
        result(&shop.owner.request("events.subscribe", topics, None).await);
        let owner = Caller::Owner;
        assert!(shop.places(&owner).is_empty());

        let set = shop.set(&owner, json!("usual"), json!({})).unwrap();
        assert_eq!(set["strictness"]["step"], "usual");
        let updated = shop.owner.read().await;
        assert_eq!(updated["name"], "strictness.updated");
        assert_eq!(updated["data"], json!({"project_id":shop.project}));
        let read = shop
            .owner
            .request("task.get", json!({"task":{"task_id":task}}), None);
        let shown = result(&read.await)["task"]["strictness"].clone();
        assert_eq!(
            (&shown["step"], &shown["source"]),
            (&json!("usual"), &json!("project"))
        );

        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &shop.project, "planner", "pm");
        let lead = running_role(&db, &shop.project, "developer", "lead");
        let branch = json!({"branch":"try"});
        std::fs::write(core.root.path().join("refs"), "refs/heads/try\n").unwrap();
        shop.set(&owner, json!("draft"), branch.clone()).unwrap();
        let project = (Value::Null, "usual".to_owned(), false);
        let both = [project.clone(), (json!("try"), "draft".into(), false)];
        assert_eq!(shop.places(&pm), both);
        let whole = json!({"why":"Faster, please."});
        for (role, step, place) in [
            (&lead, json!("fast"), &branch),
            (&lead, Value::Null, &branch),
            (&pm, json!("fast"), &whole),
        ] {
            let refused = shop.set(role, step, place.clone()).unwrap_err();
            assert_eq!(refused.code, ErrorCode::PermissionDenied);
            assert_eq!(refused.details["reason"], "owner_only");
        }
        assert_eq!(shop.places(&pm), both);

        let gone = shop.set(&owner, Value::Null, branch).unwrap();
        assert_eq!(gone["strictness"], Value::Null);
        assert_eq!(shop.places(&owner), [project]);
    });
}

#[test]
fn a_branch_that_is_gone_holds_no_step() {
    run(async {
        let core = Core::start();
        let mut shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        let refs = core.root.path().join("refs");
        let branch = json!({"branch":"try"});
        std::fs::write(&refs, "refs/remotes/origin/try\n").unwrap();
        shop.set(&owner, json!("draft"), branch.clone()).unwrap();
        let kept = [(json!("try"), "draft".to_owned(), false)];
        assert_eq!(shop.places(&owner), kept);
        // Git does not answer.
        std::fs::remove_file(&refs).unwrap();
        assert_eq!(shop.places(&owner), kept);

        let topics = json!({"topics":["tasks"],"project_id":shop.project});
        result(&shop.owner.request("events.subscribe", topics, None).await);
        std::fs::write(&refs, "refs/heads/tryout\n").unwrap();
        assert!(shop.places(&owner).is_empty());
        assert_eq!(shop.owner.read().await["name"], "strictness.updated");
        let refused = shop.set(&owner, json!("draft"), branch).unwrap_err();
        assert_eq!(refused.code, ErrorCode::NotFound);
        assert_eq!(refused.details["kind"], "branch");
    });
}

#[test]
fn a_step_that_would_stop_every_merge_is_refused() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        shop.account("0198c000-0000-7000-8000-0000000000c1", "claude_code", 0);
        shop.account("0198c000-0000-7000-8000-0000000000c2", "claude_code", 1);
        let own = |review: &str| json!({"own":{"tests":"write","review":review,"rounds":3,"care":"ask","ci":"project"}});
        for (step, more) in [
            ("careful", json!({})),
            ("maximum", json!({})),
            ("own", own("vendor")),
        ] {
            let refused = shop.set(&owner, json!(step), more).unwrap_err();
            assert_eq!(refused.code, ErrorCode::Conflict, "{step}");
            assert_eq!(refused.details["reason"], "one_maker", "{step}");
            assert_eq!(refused.details["makers"], json!(["anthropic"]), "{step}");
        }
        assert!(shop.places(&owner).is_empty());

        let second = "0198c000-0000-7000-8000-0000000000c3";
        shop.account(second, "codex", 2);
        let refused = shop.set(&owner, json!("own"), own("several")).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Unsupported);
        assert_eq!(refused.details["what"], "two_reviews");
        let db = Connection::open(core.database()).unwrap();
        for step in ["careful", "maximum"] {
            shop.set(&owner, json!(step), json!({})).unwrap();
            let held = |one_maker| [(Value::Null, step.to_owned(), one_maker)];
            assert_eq!(shop.places(&owner), held(false));

            // The step stays when the second maker goes, and the person is told.
            db.execute("UPDATE accounts SET removed_at = 1 WHERE id = ?1", [second])
                .unwrap();
            assert_eq!(shop.places(&owner), held(true));
            db.execute(
                "UPDATE accounts SET removed_at = NULL WHERE id = ?1",
                [second],
            )
            .unwrap();
        }
        shop.set(&owner, json!("usual"), json!({})).unwrap();
        assert_eq!(
            shop.places(&owner),
            [(Value::Null, "usual".to_owned(), false)]
        );
    });
}

#[test]
fn values_of_a_named_step_are_that_step() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let own = |rounds: u64| {
            json!({"own":{"tests":"none","review":"session","rounds":rounds,"care":"look",
                "ci":"skip"}})
        };
        let set = |rounds| {
            let set = shop.set(&Caller::Owner, json!("own"), own(rounds)).unwrap();
            set["strictness"].clone()
        };
        let changed = set(3);
        assert_eq!(
            (&changed["step"], &changed["own"]),
            (&json!("own"), &own(3)["own"])
        );
        let fast = set(1);
        assert_eq!((&fast["step"], fast.get("own")), (&json!("fast"), None));
    });
}

#[test]
fn the_policy_shows_the_step_and_keeps_what_was_set_by_hand() {
    run(async {
        let core = Core::start();
        let mut shop = Shop::new(&core).await;
        let get = json!({"project_id":shop.project});
        // This connection does not know the steps, as an older window.
        let read = shop.owner.request("task.policy.get", get.clone(), None);
        let mut policy = result(&read.await)["policy"].clone();
        policy["max_review_rounds"] = json!(5);
        let save = |shop: &Shop<'_>, policy: &Value| {
            let args = json!({"project_id":shop.project,"policy":policy});
            let message = json!({"t":"req","id":1,"op":"task.policy.set","args":args});
            shop.send(&Caller::Owner, message).unwrap()["policy"].clone()
        };
        assert_eq!(save(&shop, &policy), policy);
        assert!(shop.places(&Caller::Owner).is_empty());

        shop.set(&Caller::Owner, json!("usual"), json!({})).unwrap();
        let read = shop.owner.request("task.policy.get", get.clone(), None);
        let mut choice = result(&read.await)["policy"].clone();
        assert_eq!(choice["max_review_rounds"], 2);
        choice["prefix"] = json!("GO");
        assert_eq!(save(&shop, &choice), choice);
        let project = |step: &str| [(Value::Null, step.to_owned(), false)];
        assert_eq!(shop.places(&Caller::Owner), project("usual"));

        let topics = json!({"topics":["tasks"],"project_id":shop.project});
        result(&shop.owner.request("events.subscribe", topics, None).await);
        choice["max_review_rounds"] = json!(4);
        assert_eq!(save(&shop, &choice), choice);
        assert_eq!(shop.owner.read().await["name"], "strictness.updated");
        assert_eq!(shop.places(&Caller::Owner), project("own"));

        shop.set(&Caller::Owner, Value::Null, json!({})).unwrap();
        assert_eq!(shop.owner.read().await["name"], "strictness.updated");
        policy["prefix"] = json!("GO");
        let read = shop.owner.request("task.policy.get", get, None);
        assert_eq!(result(&read.await)["policy"], policy);
    });
}

#[test]
fn a_task_goes_to_the_branch_it_names_or_to_its_parents() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        let refs = |known: &str| std::fs::write(core.root.path().join("refs"), known).unwrap();
        let write = |op: &str, args: Value| {
            let id = Uuid::now_v7();
            shop.send(
                &owner,
                json!({"t":"req","id":1,"op":op,"op_id":id,"args":args}),
            )
            .map(|written| written["task"].clone())
        };
        let create = |more: Value| {
            let mut args = json!({"project_id":shop.project,"kind":"routine","title":"Copy it"});
            for (name, value) in more.as_object().unwrap() {
                args[name] = value.clone();
            }
            write("task.create", args)
        };
        refs(
            "refs/heads/try\nrefs/remotes/fork/try\nrefs/heads/server\nrefs/remotes/origin/server\n",
        );
        let whole = create(json!({"target":"try"})).unwrap();
        assert_eq!(whole["target"], json!({"branch":"try","remote":null}));
        let part = create(json!({"parent_id":whole["id"]})).unwrap();
        assert_eq!(part["target"], whole["target"]);
        assert!(create(json!({})).unwrap().get("target").is_none());

        // A typing mistake shows at once, and not at the merge.
        let refused = create(json!({"target":"tri"})).unwrap_err();
        assert_eq!(refused.code, ErrorCode::NotFound);
        assert_eq!(
            refused.details,
            *json!({"kind":"branch","id":"tri"}).as_object().unwrap()
        );

        let aim = |target: Value| {
            write("task.update", json!({"task_id":part["id"],"target":target})).unwrap()
        };
        assert_eq!(
            aim(json!("server"))["target"],
            json!({"branch":"server","remote":"origin"})
        );
        // The policy's own branch needs no look at Git.
        refs("");
        assert_eq!(aim(json!("main"))["target"]["branch"], "main");
        assert_eq!(aim(Value::Null)["target"], whole["target"]);
    });
}

#[test]
fn no_role_loosens_work_that_is_given_out() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let db = Connection::open(core.database()).unwrap();
        let first = "0198c000-0000-7000-8000-0000000000c1";
        shop.account(first, "claude_code", 0);
        let second = "0198c000-0000-7000-8000-0000000000c2";
        shop.account(second, "codex", 1);
        std::fs::write(core.root.path().join("refs"), "refs/heads/try\n").unwrap();
        shop.set(&Caller::Owner, json!("usual"), json!({})).unwrap();
        shop.set(&Caller::Owner, json!("draft"), json!({"branch":"try"}))
            .unwrap();

        let lead = running_role(&db, &shop.project, "developer", "lead");
        let write = |caller: &Caller, op: &str, args: Value| {
            let id = Uuid::now_v7();
            shop.send(
                caller,
                json!({"t":"req","id":1,"op":op,"op_id":id,"args":args}),
            )
            .map(|written| written["task"].clone())
        };
        let create = |more: Value| {
            let mut args = json!({"project_id":shop.project,"title":"Take the payment"});
            for (name, value) in more.as_object().unwrap() {
                args[name] = value.clone();
            }
            write(&lead, "task.create", args).unwrap()["id"].clone()
        };
        let change = |caller: &Caller, task: &Value, more: Value| {
            let mut args = more;
            args["task_id"] = task.clone();
            write(caller, "task.update", args).map(|task| {
                let step = &task["strictness"];
                (step["step"].clone(), step["values"]["review"].clone())
            })
        };
        let refused = |task: &Value, more: Value| {
            let refused = change(&lead, task, more).unwrap_err();
            assert_eq!(refused.code, ErrorCode::PermissionDenied);
            assert_eq!(refused.details["reason"], "owner_only");
        };
        let give = |task: &Value, worker: &str| {
            let worker = running_role(&db, &shop.project, worker, "worker");
            let to = crate::tasks::caller_holder(&worker);
            write(
                &lead,
                "task.dispatch",
                json!({"task_id":task,"to":to,"purpose":"work"}),
            )
            .unwrap();
        };
        let trial = create(json!({"kind":"routine","target":"try"}));
        let whole = create(json!({"kind":"implementation"}));
        let part = create(json!({"kind":"critical","parent_id":whole}));

        // As long as nobody works on it, the lead only corrects what they wrote.
        let shown = |review: &str| (json!("usual"), json!(review));
        let routine = json!({"kind":"routine"});
        let critical = json!({"kind":"critical"});
        assert_eq!(change(&lead, &part, routine.clone()).unwrap().1, "session");
        assert_eq!(change(&lead, &part, critical).unwrap().1, "vendor");
        let moved = change(&lead, &whole, json!({"target":"try"})).unwrap();
        assert_eq!(moved, (json!("draft"), json!("none")));
        assert_eq!(
            change(&lead, &whole, json!({"target":null})).unwrap(),
            shown("session")
        );

        give(&part, "builder");
        refused(&part, routine.clone());
        refused(&part, json!({"parent_id":trial}));
        // A part goes where the whole goes.
        refused(&whole, json!({"target":"try"}));
        // What loosens nothing stays open to the lead: a part on `try` keeps the step of the whole.
        let moved = change(&lead, &part, json!({"target":"try"})).unwrap();
        assert_eq!(moved.1, "vendor");
        assert_eq!(
            change(&lead, &whole, routine.clone()).unwrap(),
            shown("session")
        );
        give(&trial, "tester");
        assert_eq!(
            change(&lead, &trial, json!({"target":null})).unwrap(),
            shown("session")
        );
        refused(&trial, json!({"target":"try"}));
        assert_eq!(change(&Caller::Owner, &part, routine).unwrap().1, "session");
    });
}

#[test]
fn one_press_sets_the_step_that_a_pm_proposes() {
    run(async {
        let core = Core::start();
        let mut shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        std::fs::write(core.root.path().join("refs"), "refs/heads/try\n").unwrap();
        shop.set(&owner, json!("usual"), json!({})).unwrap();
        let project = (Value::Null, "usual".to_owned(), false);
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &shop.project, "planner", "pm");
        let ask = |shop: &Shop<'_>, step: Value, why: &str| {
            let asked = shop.propose(&pm, step, why).unwrap_err();
            assert_eq!(asked.code, ErrorCode::ApprovalRequired, "{asked:?}");
            assert_eq!(asked.details["reasons"], json!(["strictness"]));
            asked.details["approval_id"].as_str().unwrap().to_owned()
        };

        let mute = shop.propose(&pm, json!("draft"), " ").unwrap_err();
        assert_eq!(mute.details["pointer"], "/args/why");
        let words = "Just do it there.";
        let first = ask(&shop, json!("draft"), words);
        assert_eq!(ask(&shop, json!("draft"), words), first);
        assert_eq!(shop.places(&owner), std::slice::from_ref(&project));

        // The person corrects the PM, and only the newer card is left.
        let second = ask(&shop, json!("fast"), "Fast, not as a draft.");
        assert_eq!(
            shop.answer(&first, "approve").unwrap_err().code,
            ErrorCode::Conflict
        );
        let topics = json!({"topics":["tasks"],"project_id":shop.project});
        result(&shop.owner.request("events.subscribe", topics, None).await);
        let card = shop.answer(&second, "approve").unwrap();
        assert_eq!(card["state"], "used");
        assert_eq!(card["subject"]["text"], "Fast, not as a draft.");
        assert_eq!(
            card["subject"]["terms"]["strictness"],
            json!({"branch":"try","from":null,"before":"usual","step":"fast","after":"fast"})
        );
        assert_eq!(shop.owner.read().await["name"], "strictness.updated");
        let fast = [project.clone(), (json!("try"), "fast".into(), false)];
        assert_eq!(shop.places(&owner), fast);
        // The command comes again, and nobody is asked twice.
        let held = shop.propose(&pm, json!("fast"), "Fast, not as a draft.");
        assert_eq!(held.unwrap()["strictness"]["by"], json!({"kind":"owner"}));

        let away = ask(&shop, Value::Null, "As everywhere again.");
        shop.answer(&away, "deny").unwrap();
        assert_eq!(shop.places(&owner), fast);
        let denied = shop.propose(&pm, Value::Null, "As everywhere again.");
        assert_eq!(denied.unwrap_err().details["reason"], "denied");
    });
}

/// Event: the project is at a loose step, one branch is not, and the PM takes the branch's step away.
#[test]
fn a_step_taken_away_names_the_one_that_then_counts() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        std::fs::write(core.root.path().join("refs"), "refs/heads/try\n").unwrap();
        shop.set(&owner, json!("draft"), json!({})).unwrap();
        shop.set(&owner, json!("usual"), json!({"branch":"try"}))
            .unwrap();
        let on_try = (json!("try"), "usual".to_owned(), false);
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &shop.project, "planner", "pm");
        let away = || {
            let asked = shop.propose(&pm, Value::Null, "As everywhere.");
            let asked = asked.unwrap_err();
            assert_eq!(asked.code, ErrorCode::ApprovalRequired, "{asked:?}");
            asked.details["approval_id"].as_str().unwrap().to_owned()
        };

        // The card said "draft". By the press the project is at another step.
        let older = away();
        shop.set(&owner, json!("fast"), json!({})).unwrap();
        let refused = shop.answer(&older, "approve").unwrap_err();
        assert_eq!(refused.code, ErrorCode::ApprovalInvalid);
        assert_eq!(refused.details["reason"], "terms_changed");
        let project = (Value::Null, "fast".to_owned(), false);
        assert_eq!(shop.places(&owner), [project.clone(), on_try]);

        let card = shop.answer(&away(), "approve").unwrap();
        assert_eq!(
            card["subject"]["terms"]["strictness"],
            json!({"branch":"try","from":"usual","before":"usual","step":null,"after":"fast"})
        );
        assert_eq!(shop.places(&owner), [project]);
    });
}

/// Event: the project's step changes while the card is open, and the PM asks for the same again.
#[test]
fn a_proposal_that_comes_again_shows_what_counts_now() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        std::fs::write(core.root.path().join("refs"), "refs/heads/try\n").unwrap();
        shop.set(&owner, json!("draft"), json!({})).unwrap();
        shop.set(&owner, json!("usual"), json!({"branch":"try"}))
            .unwrap();
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &shop.project, "planner", "pm");
        let away = || {
            let asked = shop.propose(&pm, Value::Null, "As everywhere.");
            let asked = asked.unwrap_err();
            assert_eq!(asked.code, ErrorCode::ApprovalRequired, "{asked:?}");
            asked.details["approval_id"].as_str().unwrap().to_owned()
        };

        let older = away();
        assert_eq!(away(), older);
        shop.set(&owner, json!("fast"), json!({})).unwrap();
        let newer = away();
        assert_ne!(newer, older);
        assert_eq!(away(), newer);

        let refused = shop.answer(&older, "approve").unwrap_err();
        assert_eq!(refused.code, ErrorCode::Conflict);
        assert_eq!(refused.details["state"], "expired");
        let card = shop.answer(&newer, "approve").unwrap();
        assert_eq!(
            card["subject"]["terms"]["strictness"],
            json!({"branch":"try","from":"usual","before":"usual","step":null,"after":"fast"})
        );
        let project = (Value::Null, "fast".to_owned(), false);
        assert_eq!(shop.places(&owner), [project]);
    });
}

/// Event: the PM has proposed a draft, and before the press the person says to leave it as it is.
#[test]
fn a_pm_that_names_the_step_the_branch_holds_takes_its_older_card_away() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        std::fs::write(core.root.path().join("refs"), "refs/heads/try\n").unwrap();
        shop.set(&owner, json!("usual"), json!({"branch":"try"}))
            .unwrap();
        let usual = [(json!("try"), "usual".to_owned(), false)];
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &shop.project, "planner", "pm");
        let draft = || {
            let asked = shop.propose(&pm, json!("draft"), "Let it break.");
            let asked = asked.unwrap_err();
            assert_eq!(asked.code, ErrorCode::ApprovalRequired, "{asked:?}");
            asked.details["approval_id"].as_str().unwrap().to_owned()
        };
        let older = draft();
        let held = shop.propose(&pm, json!("usual"), "No, leave it.").unwrap();
        assert_eq!(held["strictness"]["step"], "usual");
        let refused = shop.answer(&older, "approve").unwrap_err();
        assert_eq!(refused.code, ErrorCode::Conflict);
        assert_eq!(refused.details["state"], "expired");
        assert_eq!(shop.places(&owner), usual);
        // Another change of mind gets a card of its own.
        assert_ne!(draft(), older);
    });
}

#[test]
fn a_press_on_an_older_card_does_not_undo_a_later_choice() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        std::fs::write(core.root.path().join("refs"), "refs/heads/try\n").unwrap();
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &shop.project, "planner", "pm");
        let asked = shop.propose(&pm, json!("draft"), "Let it break.");
        let asked = asked.unwrap_err().details["approval_id"].clone();
        shop.set(&owner, json!("usual"), json!({"branch":"try"}))
            .unwrap();
        let refused = shop.answer(asked.as_str().unwrap(), "approve").unwrap_err();
        assert_eq!(refused.code, ErrorCode::ApprovalInvalid);
        assert_eq!(refused.details["reason"], "terms_changed");
        assert_eq!(
            shop.places(&owner),
            [(json!("try"), "usual".to_owned(), false)]
        );
    });
}

#[test]
fn the_person_is_asked_before_a_role_gets_a_review_by_the_same_maker() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &shop.project, "planner", "pm");
        let author = running_role(&db, &shop.project, "builder", "worker");
        let reviewer = running_role(&db, &shop.project, "reader", "reviewer");
        let to = |role: &Caller| json!(super::super::caller_holder(role));
        let write = |by: &Caller, op: &str, args: &Value, card: Option<&str>| {
            let id = Uuid::now_v7();
            let mut message = json!({"t":"req","id":1,"op":op,"op_id":id,"args":args});
            if let Some(card) = card {
                message["approval"] = json!({"approval_id":card});
            }
            shop.send_as(by, &super::mail::principal(&core, by), message)
        };
        let handed_in = || {
            let args = json!({"project_id":shop.project,"kind":"research","title":"Report"});
            let task = write(&pm, "task.create", &args, None).unwrap()["task"]["id"].clone();
            let args = json!({"task_id":task,"to":to(&author),"purpose":"work"});
            write(&pm, "task.dispatch", &args, None).unwrap();
            let args = json!({"task_id":task,"result":"ready","summary":"Done","report":"Text",
                "not_done":[]});
            let returned = write(&author, "task.return", &args, None).unwrap();
            (task, returned["task"]["report_id"].clone())
        };
        let step = |name: &str| {
            let step = json!({"step":name,"by":{"kind":"owner"},"at":"2026-01-02T03:04:05.000Z"});
            db.execute("UPDATE projects SET strictness = ?1", [step.to_string()])
                .unwrap();
        };
        let exceptions = || -> i64 {
            let count = "SELECT count(*) FROM review_same_maker";
            db.query_row(count, [], |row| row.get(0)).unwrap()
        };
        // Without the yes nothing is written, and with it the same request goes through.
        let asks = |op: &str, args: &Value| {
            let before = exceptions();
            let asked = write(&pm, op, args, None).unwrap_err();
            assert_eq!(asked.code, ErrorCode::ApprovalRequired, "{op}: {asked:?}");
            assert_eq!(asked.details["reasons"], json!(["strictness"]), "{op}");
            assert_eq!(exceptions(), before, "{op}");
            let card = asked.details["approval_id"].as_str().unwrap().to_owned();
            let early = write(&pm, op, args, Some(&card)).unwrap_err();
            assert_eq!(early.details["reason"], "pending", "{op}: {early:?}");
            let shown = shop.answer(&card, "approve").unwrap();
            assert_eq!(shown["state"], "approved", "{op}");
            let asked = &shown["subject"]["same_maker"];
            assert_eq!(asked["task_id"], args["task_id"], "{op}");
            assert_eq!(asked["vendors"], json!(["openai"]), "{op}");
            assert_eq!(asked["why"], "It is urgent", "{op}");
            write(&pm, op, args, Some(&card)).unwrap();
            assert_eq!(exceptions(), before + 1, "{op}");
        };

        // The review was given while another session was enough.
        step("usual");
        let (task, report) = handed_in();
        let args = json!({"task_id":task,"to":to(&reviewer),"purpose":"review"});
        write(&pm, "task.dispatch", &args, None).unwrap();
        let args = json!({"task_id":task,"of":{"kind":"report","report_id":report},
            "verdict":"approve","findings":[],"report":"Approved"});
        let review = write(&reviewer, "review.submit", &args, None).unwrap()["receipt_id"].clone();
        step("careful");
        let args = json!({"task_id":task,"review_id":review,"why":"It is urgent"});
        asks("review.allow_same_maker", &args);

        let (task, _) = handed_in();
        let args = json!({"task_id":task,"to":to(&reviewer),"purpose":"review",
            "same_maker":{"why":"It is urgent"}});
        asks("task.dispatch", &args);

        // The person's own exception asks nobody.
        let (task, _) = handed_in();
        let second = running_role(&db, &shop.project, "second-reader", "reviewer");
        let args = json!({"task_id":task,"to":to(&second),"purpose":"review",
            "same_maker":{"why":"It is urgent"}});
        write(&Caller::Owner, "task.dispatch", &args, None).unwrap();
        assert_eq!(exceptions(), 3);
    });
}

#[test]
fn named_steps_apply_the_review_budget_and_test_rule_to_the_task_kind() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        let owner = Caller::Owner;
        shop.account("0198c000-0000-7000-8000-0000000000c1", "claude_code", 0);
        shop.account("0198c000-0000-7000-8000-0000000000c2", "codex", 1);

        for (step, kind, rounds, tests, review) in [
            ("usual", "implementation", 2, "own_change", "session"),
            ("usual", "critical", 4, "own_change", "vendor"),
            ("careful", "implementation", 2, "own_change", "vendor"),
            ("careful", "critical", 4, "first", "vendor"),
            ("maximum", "implementation", 4, "first", "vendor"),
            ("maximum", "critical", 4, "first", "vendor"),
        ] {
            shop.set(&owner, json!(step), json!({})).unwrap();
            let args =
                json!({"project_id":shop.project,"title":"Check effective step","kind":kind});
            let task = shop
                .send(
                    &owner,
                    json!({
                        "t":"req","id":1,"op":"task.create","op_id":Uuid::now_v7(),"args":args
                    }),
                )
                .unwrap()["task"]["id"]
                .clone();
            let get = |task: &Value| {
                shop.send(
                    &owner,
                    json!({
                        "t":"req","id":1,"op":"task.get","args":{"task":{"task_id":task}}
                    }),
                )
                .unwrap()["task"]
                    .clone()
            };
            let shown = get(&task);
            assert_eq!(shown["max_review_rounds"], rounds, "{step}/{kind}");
            assert_eq!(
                shown["strictness"]["values"]["tests"], tests,
                "{step}/{kind}"
            );
            assert_eq!(
                shown["strictness"]["values"]["review"], review,
                "{step}/{kind}"
            );

            shop.send(
                &owner,
                json!({
                    "t":"req","id":1,"op":"task.update","op_id":Uuid::now_v7(),
                    "args":{"task_id":task,"max_review_rounds":3}
                }),
            )
            .unwrap();
            assert_eq!(get(&task)["max_review_rounds"], 3, "{step}/{kind}");
        }
    });
}

#[test]
fn a_preset_upgrade_notifies_a_working_role_once_for_its_tasks() {
    run(async {
        let core = Core::start();
        let shop = Shop::new(&core).await;
        shop.account("0198c000-0000-7000-8000-0000000000c1", "claude_code", 0);
        shop.account("0198c000-0000-7000-8000-0000000000c2", "codex", 1);
        shop.set(&Caller::Owner, json!("careful"), json!({}))
            .unwrap();
        let db = Connection::open(core.database()).unwrap();
        let pm = running_role(&db, &shop.project, "planner", "pm");
        let Caller::Role { role_id, .. } = &pm else {
            unreachable!()
        };
        let mut keys = Vec::new();
        for title in ["Ordinary change", "Second change"] {
            let message = json!({
                "t":"req","id":1,"op":"task.create","op_id":Uuid::now_v7(),
                "args":{"project_id":shop.project,"title":title,"kind":"implementation"}
            });
            let task = shop.send(&pm, message).unwrap()["task"].clone();
            keys.push(task["key"].as_str().unwrap().to_owned());
        }

        let paths = core.service.platform.paths.as_ref();
        let marker = paths.dirs().state.join("strictness-presets-v2.json");
        std::fs::remove_file(marker).unwrap();
        let store = core.service.store_handle().unwrap();
        let after = |at| {
            crate::strictness::presets_upgraded(&store.lock().unwrap(), paths, at).unwrap();
            let mut rows = db
                .prepare(
                    "SELECT text, sent_at FROM messages WHERE to_role_id = ?1
                      AND json_extract(notice, '$.event') = 'strictness_changed'",
                )
                .unwrap();
            rows.query_map([role_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
        };
        let at = crate::supervisor::now();
        let notices = after(at);
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].1, at);
        for key in keys {
            assert!(notices[0].0.contains(&key), "{}", notices[0].0);
        }
        assert!(
            notices[0]
                .0
                .contains("Write tests for what you change and run those.")
        );
        assert_eq!(after(at + 1), notices);
    });
}
