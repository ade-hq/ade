//! A question that nobody answers and an event that nobody reads (tasks.md 3.6). The roles here
//! have no turns; those are in the cases of a running client (`stop_reasons/raised.rs`).

use super::*;

const STEP: Millis = 15 * 60_000;
const QUESTION: &str = "notifications.owner_question";
const UNREAD: &str = "notifications.owner_unread";

struct Shop {
    core: Core,
    db: Connection,
    project: String,
    traced: Arc<Traced>,
}

impl Shop {
    async fn open() -> Self {
        let core = Core::start();
        core.owner(&FEATURES).await.ready().await;
        let project = core.seed_project("shop");
        // The first read of the policy takes its defaults from Git, and a core that starts again
        // over the same files here has no Git (`restart_with`).
        let policy = json!({"project_id":project});
        call(&core, &Caller::Owner, "task.policy.get", policy).unwrap();
        let db = Connection::open(core.database()).unwrap();
        let shop = Self {
            core,
            db,
            project,
            traced: Arc::new(Traced::default()),
        };
        shop.restarts().await
    }

    /// The core again over the same files.
    async fn restarts(self) -> Self {
        let Self {
            core,
            db,
            project,
            traced,
        } = self;
        drop(db);
        let core = restart_with(core, vec![traced.clone()]);
        core.owner(&FEATURES).await.ready().await;
        let db = Connection::open(core.database()).unwrap();
        Self {
            core,
            db,
            project,
            traced,
        }
    }

    fn role(&self, key: &str, seat: &str) -> Caller {
        running_role(&self.db, &self.project, key, seat)
    }

    /// An operation that writes, by whoever may.
    fn act(&self, caller: &Caller, op: &str, args: Value) -> Result<Value, TaskFault> {
        let message = json!({"t":"req","id":1,"op":op,"op_id":Uuid::now_v7(),"args":args});
        let principal = principal(&self.core, caller);
        let service = &self.core.service;
        if matches!(caller, Caller::Owner) {
            service.dispatch_task_as(caller, &principal, message)
        } else {
            service.dispatch_granted_as(caller, &principal, message)
        }
        .map(Value::Object)
    }

    /// A new task of `giver` for `worker`: its id and its key.
    fn gives(&self, giver: &Caller, worker: &Caller) -> (String, String) {
        let args = json!({"project_id":self.project,"title":"Count the rows","kind":"routine"});
        let task = self.act(giver, "task.create", args).unwrap()["task"].clone();
        let args = json!({"task_id":task["id"],"to":to(worker),"purpose":"work"});
        self.act(giver, "task.dispatch", args).unwrap();
        let text = |value: &Value| value.as_str().unwrap().to_owned();
        (text(&task["id"]), text(&task["key"]))
    }

    /// A question to whoever gave the work: its id and when it was sent.
    fn asks(&self, worker: &Caller, question: &str) -> (String, Millis) {
        let args = json!({"project_id":self.project,"to":{"kind":"dispatcher"},"kind":"question",
            "text":question});
        let asked = self.act(worker, "mail.send", args).unwrap()["message"].clone();
        let id = asked["id"].as_str().unwrap().to_owned();
        let at = self.sent_at(&id);
        (id, at)
    }

    fn replies(
        &self,
        from: &Caller,
        target: &Caller,
        question: &str,
        kind: &str,
        text: &str,
    ) -> Result<Value, TaskFault> {
        let args = json!({"project_id":self.project,"to":to(target),"kind":kind,
            "reply_to":question,"text":text});
        self.act(from, "mail.send", args)
            .map(|sent| sent["message"].clone())
    }

    /// The worker gives the task back, which its dispatcher has to read: the notice's id and time.
    fn hands_in(&self, worker: &Caller, task: &str) -> (String, Millis) {
        let args = json!({"task_id":task,"result":"blocked","summary":"The table is missing"});
        self.act(worker, "task.return", args).unwrap();
        let id: String = self
            .db
            .query_row(
                "SELECT id FROM messages WHERE task_id = ?1
                     AND json_extract(notice, '$.event') = 'hand_in' ORDER BY id DESC LIMIT 1",
                [task],
                |row| row.get(0),
            )
            .unwrap();
        let at = self.sent_at(&id);
        (id, at)
    }

    fn sent_at(&self, id: &str) -> Millis {
        self.db
            .query_row("SELECT sent_at FROM messages WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .unwrap()
    }

    /// The cases look ahead of the clock, so what is sent meanwhile gets its time from the case.
    fn moves(&self, id: &str, at: Millis) {
        let moved = "UPDATE messages SET sent_at = ?2 WHERE id = ?1";
        assert_eq!(self.db.execute(moved, params![id, at]).unwrap(), 1);
    }

    fn tick(&self, at: Millis) {
        tick(&self.core, at);
    }

    /// The steps the journal has for a message, oldest first: to whom, when, and which PM.
    fn steps(&self, id: &str) -> Vec<(String, Millis, Option<String>)> {
        self.db
            .prepare(
                "SELECT json_extract(data, '$.raised_to'), at, json_extract(data, '$.to.role_id')
                 FROM task_events WHERE kind = 'raised'
                     AND json_extract(data, '$.message_id') = ?1 ORDER BY n",
            )
            .unwrap()
            .query_map([id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// The notices with this event: to whom, what they are about, their text.
    fn notices(&self, event: &str) -> Vec<(Value, Value, String)> {
        let ids: Vec<String> = self
            .db
            .prepare(
                "SELECT id FROM messages WHERE json_extract(notice, '$.event') = ?1 ORDER BY id",
            )
            .unwrap()
            .query_map([event], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        ids.iter()
            .map(|id| stored(&self.core, id))
            .map(|mail| {
                let text = mail["text"].as_str().unwrap().to_owned();
                (mail["to"].clone(), mail["notice"].clone(), text)
            })
            .collect()
    }

    /// How often the person was notified this way, over all starts of the core.
    fn told(&self, stage: &str) -> usize {
        let traced = self.traced.0.lock().unwrap();
        traced.iter().filter(|event| event.contains(stage)).count()
    }

    fn list(&self, filter: Value) -> Vec<Value> {
        let mut args = filter;
        args["project_id"] = json!(self.project);
        call(&self.core, &Caller::Owner, "mail.list", args).unwrap()["messages"]
            .as_array()
            .unwrap()
            .clone()
    }

    /// The questions that wait for the person.
    fn waiting(&self) -> Vec<String> {
        ids(&self.list(json!({"to_owner":true,"unanswered":true})))
    }

    fn unread(&self) -> Vec<String> {
        ids(&self.list(json!({"unread_raised":true})))
    }

    fn status(&self, task: &str) -> Value {
        let args = json!({"task":{"task_id":task}});
        call(&self.core, &Caller::Owner, "task.get", args).unwrap()["task"]["status"].clone()
    }
}

fn ids(messages: &[Value]) -> Vec<String> {
    messages
        .iter()
        .map(|message| message["id"].as_str().unwrap().to_owned())
        .collect()
}

fn to_pm(pm: &Caller, at: Millis) -> (String, Millis, Option<String>) {
    ("pm".into(), at, Some(role_id(pm).into()))
}

fn to_owner(at: Millis) -> (String, Millis, Option<String>) {
    ("owner".into(), at, None)
}

fn clock(at: Millis, seen: Millis) -> String {
    crate::tasks::stop_text::clock(at, seen)
}

#[test]
fn a_question_goes_to_the_pm_and_then_to_the_person_once_each_also_over_a_restart() {
    run(async {
        let mut shop = Shop::open().await;
        let pm = shop.role("planner", "pm");
        let lead = shop.role("developer", "lead");
        let worker = shop.role("builder", "worker");
        let (task, key) = shop.gives(&lead, &worker);
        let (question, sent) = shop.asks(&worker, "Which of the two tables do I change?");
        let asked = stored(&shop.core, &question);
        assert_eq!(asked["to"], to(&lead));
        assert_eq!(asked["task_id"], task.as_str(), "it is about this task");
        assert!(asked.get("raised").is_none());

        shop.tick(sent + STEP - 1);
        assert!(shop.steps(&question).is_empty());
        let first = sent + STEP;
        shop.tick(first);
        let one = vec![to_pm(&pm, first)];
        assert_eq!(shop.steps(&question), one);
        let told = shop.notices("unanswered");
        assert_eq!(told.len(), 1, "{told:?}");
        let (reader, about, text) = &told[0];
        assert_eq!(*reader, to(&pm));
        assert_eq!(about["message_id"], question.as_str());
        let row: i64 = shop
            .db
            .query_row(
                "SELECT n FROM task_events WHERE kind = 'raised'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(about["n"], row);
        assert_eq!(
            *text,
            format!(
                "{key}: builder asked developer a question at {} and has no answer.\n\n\
                 Which of the two tables do I change?\n\n\
                 Answer it if you can: ade mail send --to builder --task {key} --reply {question} \
                 --text-file <file>\nThe first answer counts, and developer hears of it. If you \
                 need time, send the same with --no-answer: the 15 minutes start again. After \
                 them the person is asked.",
                clock(sent, first)
            )
        );
        assert!(shop.waiting().is_empty());
        assert_ne!(shop.status(&task), "owner");

        // The step is stored, so a core that starts between the two repeats nothing.
        shop = shop.restarts().await;
        shop.tick(first + STEP - 1);
        assert_eq!(shop.steps(&question), one);
        assert_eq!(shop.told(QUESTION), 0);
        let second = first + STEP;
        shop.tick(second);
        let both = vec![to_pm(&pm, first), to_owner(second)];
        assert_eq!(shop.steps(&question), both);
        assert_eq!(shop.told(QUESTION), 1);
        assert_eq!(shop.waiting(), [question.as_str()]);
        assert_eq!(shop.status(&task), "owner");
        assert_eq!(
            stored(&shop.core, &question)["raised"],
            json!({"to":"owner","at":crate::supervisor::timestamp(second),"pm":role_id(&pm)})
        );

        shop = shop.restarts().await;
        shop.tick(second + 10 * STEP);
        assert_eq!(shop.steps(&question), both);
        assert_eq!(shop.notices("unanswered").len(), 1);
        assert_eq!(shop.told(QUESTION), 1);
    });
}

#[test]
fn after_a_sleep_longer_than_both_times_the_pm_still_has_its_own() {
    run(async {
        let shop = Shop::open().await;
        let pm = shop.role("planner", "pm");
        let lead = shop.role("developer", "lead");
        let worker = shop.role("builder", "worker");
        shop.gives(&lead, &worker);
        let (question, sent) = shop.asks(&worker, "Which one?");
        let woke = sent + 10 * 60 * 60_000;
        shop.tick(woke);
        shop.tick(woke + STEP - 1);
        assert_eq!(shop.steps(&question), [to_pm(&pm, woke)]);
        shop.tick(woke + STEP);
        assert_eq!(
            shop.steps(&question),
            [to_pm(&pm, woke), to_owner(woke + STEP)]
        );
    });
}

#[test]
fn the_first_answer_counts_from_whichever_step_it_comes() {
    run(async {
        let shop = Shop::open().await;
        let pm = shop.role("planner", "pm");
        let lead = shop.role("developer", "lead");
        for (steps, key) in [(0, "first"), (1, "second"), (2, "third")] {
            let worker = shop.role(key, "worker");
            let (task, task_key) = shop.gives(&lead, &worker);
            let (question, sent) = shop.asks(&worker, "Which one?");
            for step in 1..=steps {
                shop.tick(sent + step * STEP);
            }
            let taken = shop.steps(&question);
            assert_eq!(taken.len(), usize::try_from(steps).unwrap(), "{key}");
            // Whoever has not been asked may not answer.
            for (early, caller) in [(1, &pm), (2, &Caller::Owner)] {
                if steps < early {
                    let refused = shop
                        .replies(caller, &worker, &question, "answer", "The first.")
                        .unwrap_err();
                    assert_eq!(refused.details["reason"], "outside_scope", "{key}");
                }
            }
            let (by, name) = match steps {
                0 => (&lead, "developer"),
                1 => (&pm, "planner"),
                _ => (&Caller::Owner, "the person"),
            };
            let wrong = if steps == 0 { &pm } else { &lead };
            let refused = shop
                .replies(by, wrong, &question, "answer", "The second.")
                .unwrap_err();
            assert_eq!(refused.code, ErrorCode::InvalidArgument, "{key}");
            assert_eq!(refused.details["pointer"], "/args/to", "{key}");

            let before = shop.notices("answered").len();
            let answer = shop
                .replies(by, &worker, &question, "answer", "The second.")
                .unwrap();
            assert_eq!(answer["kind"], "answer", "{key}");
            assert_eq!(
                stored(&shop.core, &question)["delivery"]["state"],
                "acked",
                "{key}"
            );
            let heard = shop.notices("answered").split_off(before);
            if steps == 0 {
                assert!(heard.is_empty(), "it answered itself: {heard:?}");
            } else {
                assert_eq!(heard.len(), 1, "{key}: {heard:?}");
                let (reader, about, text) = &heard[0];
                assert_eq!(*reader, to(&lead), "{key}");
                assert_eq!(about["message_id"], question.as_str(), "{key}");
                assert!(about["n"].is_null(), "{key}");
                assert_eq!(
                    *text,
                    format!(
                        "{task_key}: {name} answered the question that {key} asked you at {}. \
                         {key} has the answer.\n\nQuestion: Which one?\n\nAnswer: The second.",
                        clock(sent, now())
                    )
                );
            }
            // Another answer comes too late: a message, and no second decision.
            let late = shop
                .replies(&lead, &worker, &question, "answer", "The first.")
                .unwrap();
            assert_eq!(late["kind"], "note", "{key}");
            shop.tick(sent + 20 * STEP);
            assert_eq!(shop.steps(&question), taken, "{key}");
            assert!(shop.waiting().is_empty(), "{key}");
            assert_ne!(shop.status(&task), "owner", "{key}");
            assert_eq!(shop.notices("answered").len(), before + heard.len());
        }
    });
}

#[test]
fn a_reply_without_an_answer_gives_the_step_its_time_again() {
    run(async {
        let shop = Shop::open().await;
        let pm = shop.role("planner", "pm");
        let lead = shop.role("developer", "lead");
        let worker = shop.role("builder", "worker");
        shop.gives(&lead, &worker);
        let (question, sent) = shop.asks(&worker, "Which one?");
        let busy = |from: &Caller, at: Millis| {
            let note = shop
                .replies(from, &worker, &question, "note", "I look into it.")
                .unwrap();
            shop.moves(note["id"].as_str().unwrap(), at);
        };
        busy(&lead, sent + 10 * 60_000);
        let read = stored(&shop.core, &question);
        assert_eq!(read["delivery"]["state"], "acked", "its reader is on it");
        let first = sent + 10 * 60_000 + STEP;
        shop.tick(first - 1);
        assert!(shop.steps(&question).is_empty());
        shop.tick(first);
        assert_eq!(shop.steps(&question), [to_pm(&pm, first)]);
        busy(&pm, first + 5 * 60_000);
        let second = first + 5 * 60_000 + STEP;
        shop.tick(second - 1);
        assert_eq!(shop.steps(&question).len(), 1);
        shop.tick(second);
        assert_eq!(shop.steps(&question), [to_pm(&pm, first), to_owner(second)]);
    });
}

#[test]
fn a_reply_of_the_pm_leaves_the_question_unread_for_the_one_who_was_asked() {
    run(async {
        let shop = Shop::open().await;
        let pm = shop.role("planner", "pm");
        let lead = shop.role("developer", "lead");
        let worker = shop.role("builder", "worker");
        shop.gives(&lead, &worker);
        let (question, sent) = shop.asks(&worker, "Which one?");
        shop.tick(sent + STEP);
        shop.replies(&pm, &worker, &question, "note", "I look into it.")
            .unwrap();
        assert_delivery(&shop.core, &question, "queued", 0);
        let read = inbox(&shop.core, &lead);
        assert_eq!(ids(&read), [question.as_str()]);
    });
}

#[test]
fn the_step_to_the_pm_falls_away_without_one_or_when_it_is_involved() {
    run(async {
        // No PM, two of them without a policy, the PM gave the task, the PM asks.
        for (pms, giver, asker) in [
            (0, "lead", "worker"),
            (2, "lead", "worker"),
            (1, "pm", "worker"),
            (1, "lead", "pm"),
        ] {
            let shop = Shop::open().await;
            let pms: Vec<_> = (0..pms)
                .map(|n| shop.role(&format!("planner-{n}"), "pm"))
                .collect();
            let lead = shop.role("developer", "lead");
            let worker = shop.role("builder", "worker");
            let giver = if giver == "pm" { &pms[0] } else { &lead };
            let asker = if asker == "pm" { &pms[0] } else { &worker };
            let (task, _) = shop.gives(giver, asker);
            let (question, sent) = shop.asks(asker, "Which one?");
            shop.tick(sent + STEP - 1);
            assert!(shop.steps(&question).is_empty());
            shop.tick(sent + STEP);
            let person = vec![to_owner(sent + STEP)];
            assert_eq!(shop.steps(&question), person);
            assert_eq!(shop.waiting(), [question.as_str()]);
            assert_eq!(shop.told(QUESTION), 1);

            // The same for a dispatcher that does not read; the PM is then not the asker.
            shop.replies(giver, asker, &question, "answer", "The second.")
                .unwrap();
            inbox(&shop.core, giver);
            let (hand_in, sent) = shop.hands_in(asker, &task);
            shop.tick(sent + STEP);
            let steps = shop.steps(&hand_in);
            if pms.len() == 1 && giver == &lead {
                assert_eq!(steps, [to_pm(&pms[0], sent + STEP)]);
            } else {
                assert_eq!(steps, [to_owner(sent + STEP)]);
                assert_eq!(shop.told(UNREAD), 1);
            }
            assert!(shop.notices("unanswered").is_empty());
        }
    });
}

#[test]
fn only_a_question_to_the_dispatcher_goes_up_and_only_while_its_work_is_open() {
    run(async {
        let shop = Shop::open().await;
        shop.role("planner", "pm");
        let lead = shop.role("developer", "lead");
        let other = shop.role("reader", "lead");
        let worker = shop.role("builder", "worker");
        let (task, _) = shop.gives(&lead, &worker);
        let aside = json!({"project_id":shop.project,"to":to(&worker),"kind":"question",
            "text":"Do you know?"});
        let aside = shop.act(&other, "mail.send", aside).unwrap()["message"]["id"].clone();
        let (question, sent) = shop.asks(&worker, "Which one?");
        shop.hands_in(&worker, &task);
        inbox(&shop.core, &lead);
        shop.tick(sent + 10 * STEP);
        assert!(shop.steps(&question).is_empty(), "its work is over");
        assert!(shop.steps(aside.as_str().unwrap()).is_empty());
        let open = ids(&shop.list(json!({"unanswered":true})));
        assert_eq!(open, [aside.as_str().unwrap()]);
        let late = shop
            .replies(&lead, &worker, &question, "answer", "The second.")
            .unwrap();
        assert_eq!(late["kind"], "note");
        assert!(shop.notices("answered").is_empty());
    });
}

#[test]
fn a_question_of_the_owner_takes_an_answer_only_to_the_owner() {
    run(async {
        let shop = Shop::open().await;
        let lead = shop.role("developer", "lead");
        let worker = shop.role("builder", "worker");
        shop.gives(&lead, &worker);
        let question = json!({"project_id":shop.project,"to":to(&worker),"kind":"question",
            "text":"How long will it take?"});
        let question = shop.act(&Caller::Owner, "mail.send", question).unwrap();
        let question = question["message"]["id"].as_str().unwrap();
        // `ade mail send --reply <id>` without `--to` goes to whoever gave the task.
        let astray = json!({"project_id":shop.project,"to":{"kind":"dispatcher"},"kind":"answer",
            "reply_to":question,"text":"An hour."});
        let refused = shop.act(&worker, "mail.send", astray).unwrap_err();
        assert_eq!(refused.code, ErrorCode::InvalidArgument);
        assert_eq!(refused.details["pointer"], "/args/to");
        let answered = || -> bool {
            let read = "SELECT answered_at IS NOT NULL FROM messages WHERE id = ?1";
            shop.db
                .query_row(read, [question], |row| row.get(0))
                .unwrap()
        };
        assert!(!answered(), "the owner still waits");

        let answer = shop
            .replies(&worker, &Caller::Owner, question, "answer", "An hour.")
            .unwrap();
        assert_eq!(answer["kind"], "answer");
        assert_eq!(answer["to"], to(&Caller::Owner));
        assert!(answered());
    });
}

#[test]
fn a_new_holder_is_the_one_who_was_asked_and_the_times_go_on() {
    run(async {
        let shop = Shop::open().await;
        let pm = shop.role("planner", "pm");
        let lead = shop.role("developer", "lead");
        let next = shop.role("finisher", "lead");
        let worker = shop.role("builder", "worker");
        let (task, _) = shop.gives(&lead, &worker);
        let painter = shop.role("painter", "worker");
        let (returned, _) = shop.gives(&lead, &painter);
        let (question, sent) = shop.asks(&worker, "Which one?");
        let (hand_in, unread) = shop.hands_in(&painter, &returned);
        // The lead has read the question, and nothing else.
        let read = json!({"message_ids":[question]});
        call(&shop.core, &lead, "mail.ack", read).unwrap();
        let first = sent.max(unread) + STEP;
        shop.tick(first);
        assert_eq!(shop.steps(&question), [to_pm(&pm, first)]);
        assert_eq!(shop.steps(&hand_in), [to_pm(&pm, first)]);

        let args = json!({"project_id":shop.project,"from":to(&lead),"to":to(&next)});
        shop.act(&pm, "task.reassign", args).unwrap();
        for id in [&question, &hand_in] {
            assert_eq!(stored(&shop.core, id)["to"], to(&next));
            assert_delivery(&shop.core, id, "queued", 0);
        }
        shop.tick(first + STEP - 1);
        assert_eq!(shop.steps(&question).len(), 1);
        let second = first + STEP;
        shop.tick(second);
        for id in [&question, &hand_in] {
            assert_eq!(shop.steps(id), [to_pm(&pm, first), to_owner(second)]);
        }
        assert_eq!(shop.notices("unanswered").len(), 1);
        assert_eq!(shop.notices("unread").len(), 1);

        let refused = shop
            .replies(&lead, &worker, &question, "answer", "The first.")
            .unwrap_err();
        assert_eq!(refused.details["reason"], "outside_scope");
        shop.replies(&Caller::Owner, &worker, &question, "answer", "The second.")
            .unwrap();
        let heard = shop.notices("answered");
        assert_eq!(heard.len(), 1, "{heard:?}");
        assert_eq!(heard[0].0, to(&next));
        assert_ne!(shop.status(&task), "owner");
    });
}

#[test]
fn unread_events_are_one_case_with_one_notice_for_each_step() {
    run(async {
        let mut shop = Shop::open().await;
        let pm = shop.role("planner", "pm");
        let lead = shop.role("developer", "lead");
        let returned = |shop: &Shop, key: &str| {
            let worker = shop.role(key, "worker");
            let (task, key) = shop.gives(&lead, &worker);
            let (id, sent) = shop.hands_in(&worker, &task);
            (id, sent, task, key)
        };
        let (one, sent, task, key) = returned(&shop, "first");
        let (two, ..) = returned(&shop, "second");
        shop.moves(&two, sent + 60_000);
        shop.tick(sent + STEP - 1);
        assert!(shop.steps(&one).is_empty());
        let first = sent + STEP;
        shop.tick(first);
        for id in [&one, &two] {
            assert_eq!(shop.steps(id), [to_pm(&pm, first)]);
        }
        let told = shop.notices("unread");
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(told[0].0, to(&pm));
        assert_eq!(told[0].1["message_id"], one.as_str());
        assert_eq!(
            told[0].2,
            format!(
                "developer does not read messages about its tasks. Unread: 2. The oldest is the \
                 hand-in of {key} at {}.\nA message to it only joins the unread ones.\nLook: ade \
                 task show {key}, ade dialogue developer\nIf it will not go on, give its tasks to \
                 another role: ade task reassign --from developer --to <role>\nIf nothing is read \
                 in 15 minutes, the person is told.",
                clock(sent, first)
            )
        );

        // One that joins stands at the step of the case, and its time does not begin anew.
        let (three, ..) = returned(&shop, "third");
        shop.moves(&three, first + 60_000);
        shop.tick(first + 2 * 60_000);
        assert_eq!(shop.steps(&three), [to_pm(&pm, first)]);
        assert!(shop.unread().is_empty());
        let second = first + STEP;
        shop.tick(second);
        for id in [&one, &two, &three] {
            assert_eq!(shop.steps(id), [to_pm(&pm, first), to_owner(second)]);
        }
        assert_eq!(shop.told(UNREAD), 1);
        let (four, ..) = returned(&shop, "fourth");
        shop.moves(&four, second + 60_000);
        shop.tick(second + 2 * 60_000);
        assert_eq!(shop.steps(&four), [to_pm(&pm, first), to_owner(second)]);
        assert_eq!(shop.unread(), [&four, &three, &two, &one].map(Clone::clone));
        assert_eq!(shop.notices("unread").len(), 1);
        assert_eq!(shop.told(UNREAD), 1);

        // What happened to a closed task keeps nobody waiting.
        let args = json!({"task_id":task,"outcome":"abandoned","withdraw":true});
        shop.act(&Caller::Owner, "task.close", args).unwrap();
        let open = [&four, &three, &two].map(Clone::clone);
        assert_eq!(shop.unread(), open);

        shop = shop.restarts().await;
        shop.tick(second + 10 * STEP);
        assert_eq!(shop.unread(), open);
        for id in &open {
            assert_eq!(shop.steps(id).len(), 2);
        }
        assert_eq!(shop.notices("unread").len(), 1);
        assert_eq!(shop.told(UNREAD), 1);
    });
}

#[test]
fn an_event_after_everything_was_read_is_a_case_of_its_own() {
    run(async {
        let shop = Shop::open().await;
        let pm = shop.role("planner", "pm");
        let lead = shop.role("developer", "lead");
        for (key, cases) in [("first", 1), ("second", 2)] {
            let worker = shop.role(key, "worker");
            let (task, _) = shop.gives(&lead, &worker);
            let (hand_in, sent) = shop.hands_in(&worker, &task);
            let (pm_at, owner_at) = (sent + STEP, sent + 2 * STEP);
            shop.tick(pm_at);
            shop.tick(owner_at);
            let steps = [to_pm(&pm, pm_at), to_owner(owner_at)];
            assert_eq!(shop.steps(&hand_in), steps, "{key}");
            assert_eq!(shop.unread(), [hand_in.as_str()], "{key}");
            assert_eq!(shop.notices("unread").len(), cases, "{key}");
            assert_eq!(shop.told(UNREAD), cases, "{key}");
            assert!(!inbox(&shop.core, &lead).is_empty(), "{key}");
            assert!(shop.unread().is_empty(), "{key}");
        }
    });
}

#[test]
fn a_session_that_does_not_read_goes_up_by_the_clock_under_its_name() {
    run(async {
        let shop = Shop::open().await;
        let pm = shop.role("planner", "pm");
        let lead = session(&shop.db, &shop.project, "external-lead");
        let worker = shop.role("builder", "worker");
        let (task, key) = shop.gives(&lead, &worker);
        let (hand_in, sent) = shop.hands_in(&worker, &task);
        shop.tick(sent + STEP);
        shop.tick(sent + 2 * STEP);
        assert_eq!(
            shop.steps(&hand_in),
            [to_pm(&pm, sent + STEP), to_owner(sent + 2 * STEP)]
        );
        assert_eq!(shop.told(UNREAD), 1);
        let text = &shop.notices("unread")[0].2;
        assert!(
            text.starts_with("session:external-lead does not read messages about its tasks."),
            "{text}"
        );
        // A session has no dialogue here.
        assert!(
            text.contains(&format!("\nLook: ade task show {key}\n")),
            "{text}"
        );
    });
}

#[test]
fn the_first_message_of_a_worker_says_how_to_ask_unless_the_owner_gave_the_task() {
    run(async {
        let shop = Shop::open().await;
        for (key, by_lead) in [("painter", false), ("builder", true)] {
            // While a lead runs, a task of the owner goes to it first.
            let lead = by_lead.then(|| shop.role("developer", "lead"));
            let worker = shop.role(key, "worker");
            let (task, task_key) = shop.gives(lead.as_ref().unwrap_or(&Caller::Owner), &worker);
            let prompt: String = shop
                .db
                .query_row(
                    "SELECT text FROM messages WHERE task_id = ?1 AND to_role_id = ?2
                         AND json_extract(notice, '$.event') = 'dispatched'",
                    params![task, role_id(&worker)],
                    |row| row.get(0),
                )
                .unwrap();
            let line = format!(
                "\nIf you need an answer and can go on after it: ade mail send --question --task \
                 {task_key} --text-file <file>, then ade event wait. Do not use your own question \
                 dialog: nobody may be at your screen.\n"
            );
            assert_eq!(prompt.contains(&line), by_lead, "{prompt}");
        }
    });
}
