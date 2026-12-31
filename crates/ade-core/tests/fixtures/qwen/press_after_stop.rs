//! A person's press on a Qwen Code account after its subscription's 402. adehq has no way to ask Qwen
//! Code for its limits, so the press puts a question at once where work may cost money.

use super::*;

const NEXT: &str = "00000000-0000-4000-8000-000000000003########1";

/// `cleared`: another agent's turn on the account ended well since, which takes away the reading that
/// the 402 left (accounts.md 4.1). The stopped agent still stands at its limit.
fn stopped(overage: &str, cleared: bool) -> Setup {
    let mut setup = at_limit(false, false);
    let terms = json!({"account_id":setup.source, "overage":overage});
    ok(setup.fixture.read("account.update", terms));
    if cleared {
        clear(&setup);
    }
    setup
}

fn clear(setup: &Setup) {
    let forget = "DELETE FROM account_readings WHERE account_id = ?1";
    let id = setup.source.as_str().unwrap();
    assert_eq!(setup.fixture.db().execute(forget, [id]).unwrap(), 1);
}

fn press(overage: &str, resume: bool, cleared: bool) -> (Setup, Value) {
    let mut setup = stopped(overage, cleared);
    let answer = if resume {
        let args = resume_of(&setup, setup.generation());
        setup.fixture.write("agent.relaunch", args)
    } else {
        let team = "UPDATE projects SET agent_mode = 'team' WHERE id = ?1";
        let project = [setup.fixture.project.as_str()];
        assert_eq!(setup.fixture.db().execute(team, project).unwrap(), 1);
        let mut args = setup.fixture.start_args();
        args["client"] = json!("qwen_code");
        args["account_id"] = setup.source.clone();
        args["role"] = json!({"key":"other", "title":"Other"});
        setup.fixture.write("agent.start", args)
    };
    println!("ADE1105 {overage}, resume {resume}, cleared {cleared}: {answer}");
    (setup, answer)
}

fn resume_of(setup: &Setup, generation: u64) -> Value {
    json!({"role_id":setup.first["role"]["id"], "session":"resume",
        "expect_generation":generation, "grace_ms":0})
}

/// The question that the press puts, and nothing has started.
fn asks<'a>(setup: &Setup, answer: &'a Value, cleared: bool, launches: usize) -> &'a Value {
    assert_eq!(answer["ok"], false, "started without a question: {answer}");
    assert_eq!(setup.launches.lock().unwrap().len(), launches, "{answer}");
    let field = if cleared {
        "confirm_unknown_limit"
    } else {
        "confirm_full_limit"
    };
    let offer = &answer["error"]["details"][field];
    assert_eq!(offer["may_charge_extra"], true, "{answer}");
    offer
}

/// The person says yes to this question, and the session goes on in the second generation.
fn says_yes(setup: &mut Setup, asked: &Value, cleared: bool) {
    let offer = asks(setup, asked, cleared, 1);
    let (field, mut yes) = if cleared {
        (
            "confirm_unknown_limit",
            json!({"offer_id":offer["offer_id"]}),
        )
    } else {
        ("confirm_full_limit", json!({"read_at":offer["read_at"]}))
    };
    yes["confirm_extra_charge"] = json!(true);
    let first = setup.generation();
    let mut args = resume_of(setup, first);
    args[field] = yes;
    args["expect_account_id"] = setup.source.clone();
    let answer = setup.fixture.write("agent.relaunch", args);
    assert_eq!(answer["ok"], true, "a fair yes was refused: {answer}");
    let (tab, record) = (setup.tab(), setup.record());
    setup.fixture.qw_wait_generation(&tab, first + 1);
    poll("the second Qwen start", || {
        (setup.launches.lock().unwrap().len() == 2).then_some(())
    });
    setup.resumed(first + 1, &record);
    poll("the resumed session", || {
        let listed = setup.fixture.qw_tab(&tab);
        (listed["agent"]["session"]["verification"] == "verified").then_some(())
    });
}

/// One turn of the resumed session: its record, then its hooks, until the agent stands in `state`.
fn turn(setup: &mut Setup, answered: &str, end: Value, state: &str) {
    let (tab, record, id) = (setup.tab(), setup.record(), setup.id.clone());
    let generation = setup.generation() + 1;
    let before = fs::read_to_string(&record).unwrap();
    fs::write(&record, format!("{}\n{answered}\n", before.trim_end())).unwrap();
    let since = setup.fixture.qw_tab(&tab)["agent"]["state_since"].clone();
    assert!(since.is_string());
    let name = end["hook_event_name"].as_str().unwrap().to_owned();
    let begins = json!({"hook_event_name":"UserPromptSubmit"});
    for (event, mut payload) in [("UserPromptSubmit", begins), (name.as_str(), end)] {
        payload["session_id"] = json!(id);
        payload["prompt_id"] = json!(NEXT);
        setup.fixture.qw_report(&tab, generation, event, payload);
    }
    poll("the end of the turn", || {
        let agent = &setup.fixture.qw_tab(&tab)["agent"];
        (agent["state"] == state && agent["state_since"] != since).then_some(())
    });
}

#[test]
fn a_press_after_a_402_puts_the_question_where_work_may_cost_money() {
    for resume in [true, false] {
        for cleared in [false, true] {
            let (setup, answer) = press("unknown", resume, cleared);
            asks(&setup, &answer, cleared, 1);
        }
    }
}

/// While the reading of the 402 is there, the used-up limit has its own question.
#[test]
fn a_press_after_a_402_starts_where_work_is_known_to_cost_nothing() {
    for resume in [true, false] {
        let (setup, answer) = press("none", resume, true);
        assert_eq!(answer["ok"], true, "{answer}");
        poll("the start", || {
            (setup.launches.lock().unwrap().len() == 2).then_some(())
        });
    }
}

/// The end of the stopped agent does not end its stop.
#[test]
fn a_press_after_a_402_asks_also_once_the_stopped_agent_has_ended() {
    for cleared in [false, true] {
        let mut setup = stopped("unknown", cleared);
        let args = json!({"role_id":setup.first["role"]["id"],
            "expect_generation":setup.generation(), "grace_ms":0});
        ok(setup.fixture.write("agent.stop", args));
        let tab = setup.tab();
        poll("the end of the agent", || {
            (setup.fixture.qw_tab(&tab)["state"] == "exited").then_some(())
        });
        let args = resume_of(&setup, setup.generation());
        let answer = setup.fixture.write("agent.relaunch", args);
        println!("ADE1105 after the end of the agent, cleared {cleared}: {answer}");
        asks(&setup, &answer, cleared, 1);
    }
}

/// The stop ends with a good turn of the agent that came to it: one yes, that turn, and the next
/// press asks nobody.
#[test]
fn a_press_after_a_yes_and_a_good_turn_of_that_agent_asks_nobody() {
    for cleared in [false, true] {
        let (mut setup, asked) = press("unknown", true, cleared);
        says_yes(&mut setup, &asked, cleared);
        // The answer of the subscription in the session's record.
        let answered = json!({"type":"system", "subtype":"ui_telemetry", "sessionId":setup.id,
            "systemPayload":{"uiEvent":{"event.name":"qwen-code.api_response",
                "prompt_id":NEXT, "status_code":200, "auth_type":"qwen-subscription"}}});
        let end = json!({"hook_event_name":"Stop"});
        turn(&mut setup, &answered.to_string(), end, "waiting_input");

        let args = resume_of(&setup, setup.generation() + 1);
        let answer = setup.fixture.write("agent.relaunch", args);
        println!("ADE1105 after a good turn of Qwen Code, cleared {cleared}: {answer}");
        assert_eq!(answer["ok"], true, "a good turn did not end the stop");
        poll("the start", || {
            (setup.launches.lock().unwrap().len() == 3).then_some(())
        });
    }
}

/// One yes is for one stop: a new 402 of the same agent puts a new question.
#[test]
fn a_press_after_a_yes_and_a_new_402_asks_again() {
    for cleared in [false, true] {
        let (mut setup, asked) = press("unknown", true, cleared);
        says_yes(&mut setup, &asked, cleared);
        let end = json!({"hook_event_name":"StopFailure", "error":"billing_error",
            "error_details":"402 quota exhausted"});
        turn(&mut setup, &RECORD.replace(PROMPT, NEXT), end, "at_limit");
        if cleared {
            clear(&setup);
        }

        let args = resume_of(&setup, setup.generation() + 1);
        let answer = setup.fixture.write("agent.relaunch", args);
        println!("ADE1105 after a new 402, cleared {cleared}: {answer}");
        let offer = asks(&setup, &answer, cleared, 2);
        let field = if cleared { "offer_id" } else { "read_at" };
        let first = if cleared {
            &asked["error"]["details"]["confirm_unknown_limit"]
        } else {
            &asked["error"]["details"]["confirm_full_limit"]
        };
        assert_ne!(offer[field], first[field], "{answer}");
    }
}

impl Setup {
    /// This generation of the agent is stopped by a person, and its client has exited.
    fn ends(&mut self, generation: u64) {
        let args = json!({"role_id":self.first["role"]["id"],
            "expect_generation":generation, "grace_ms":0});
        ok(self.fixture.write("agent.stop", args));
        let tab = self.tab();
        poll("the end of the agent", || {
            (self.fixture.qw_tab(&tab)["state"] == "exited").then_some(())
        });
    }

    /// The agent works in a team, and the owner's connection gives tasks.
    fn in_a_team(&mut self) {
        let mut connection = self.fixture.core.connect();
        let mut greeting = hello();
        greeting["features"] = json!(["agents", "accounts", "tasks", "control"]);
        self.fixture.core.write(&mut *connection, &greeting);
        let welcome = self.fixture.core.read(&mut *connection);
        assert_eq!(welcome["features"], greeting["features"]);
        self.fixture.connection = connection;
        let team = json!({"project_id":self.fixture.project, "mode":"team"});
        ok(self.fixture.read("project.set_agent_mode", team));
        let worker = json!({"role_id":self.first["role"]["id"], "set":"worker"});
        ok(self.fixture.read("role.set_control", worker));
        // The project's folder is no repository, so its policy is not read from one.
        let policy = json!({"prefix":"FIX", "target":{"branch":"main", "remote":null},
            "independence":"role", "max_review_rounds":2,
            "handin":{"pushed":false, "ci":{"mode":"none"}}, "ci":{"mode":"none"},
            "refuse_attribution":false, "require_files_named":false});
        let policy = json!({"project_id":self.fixture.project, "policy":policy});
        ok(self.fixture.read("task.policy.set", policy));
    }

    /// A task for the agent, which comes to it as a letter.
    fn gives(&mut self, title: &str) {
        let task = json!({"project_id":self.fixture.project, "kind":"research", "title":title});
        let task = ok(self.fixture.write("task.create", task))["task"]["id"].clone();
        let given = json!({"task_id":task, "purpose":"work",
            "to":{"kind":"role", "role_id":self.first["role"]["id"]}});
        let given = self.fixture.write("task.dispatch", given);
        println!("ADE1105 the task {title}: {given}");
        assert_eq!(given["ok"], true, "{given}");
    }

    /// A letter without a task. The role still has its first one and takes no second beside it.
    fn writes(&mut self, text: &str) {
        let to = json!({"kind":"role", "role_id":self.first["role"]["id"]});
        let letter = json!({"project_id":self.fixture.project, "to":to, "text":text});
        let sent = self.fixture.write("mail.send", letter);
        assert_eq!(sent["ok"], true, "{sent}");
        let project = json!({"project_id":self.fixture.project});
        let mail = ok(self.fixture.read("mail.list", project))["messages"].clone();
        let mut mail = mail.as_array().unwrap().iter();
        let letter = mail.find(|letter| letter["text"] == text).unwrap();
        println!("ADE1105 the letter: {letter}");
        assert!(letter["task_id"].is_null(), "{letter}");
        assert_eq!(
            letter["to"]["role_id"], self.first["role"]["id"],
            "{letter}"
        );
    }

    /// Nothing of a limit keeps the agent or its letters.
    fn free(&mut self, when: &str) {
        let tab = self.tab();
        let tab = self.fixture.qw_tab(&tab);
        println!("ADE1105 {when}: {} {}", tab["agent"]["state"], tab["waits"]);
        assert_ne!(tab["agent"]["state"], "at_limit", "{when}: {tab}");
        assert_ne!(tab["waits"]["reason"], "limit", "{when}: {tab}");
    }
}

/// A good turn ended the stop, and the end of that agent does not bring it back.
#[test]
fn a_press_after_a_good_turn_asks_nobody_also_once_that_agent_has_ended() {
    let (mut setup, asked) = press("unknown", true, true);
    says_yes(&mut setup, &asked, true);
    let answered = json!({"type":"system", "subtype":"ui_telemetry", "sessionId":setup.id,
        "systemPayload":{"uiEvent":{"event.name":"qwen-code.api_response",
            "prompt_id":NEXT, "status_code":200, "auth_type":"qwen-subscription"}}});
    let end = json!({"hook_event_name":"Stop"});
    turn(&mut setup, &answered.to_string(), end, "waiting_input");
    let second = setup.generation() + 1;
    setup.ends(second);
    let args = resume_of(&setup, second);
    let answer = setup.fixture.write("agent.relaunch", args);
    println!("ADE1105 after a good turn and the end of the agent: {answer}");
    assert_eq!(answer["ok"], true, "an ended stop came back: {answer}");
}

/// The letter that waited at the limit goes with the start that the person said yes to, and none
/// waits for that limit after it.
#[test]
fn a_letter_goes_with_the_yes_and_waits_for_no_limit_after_it() {
    for ended in [false, true] {
        let mut setup = stopped("unknown", true);
        setup.in_a_team();
        setup.gives("Count the rows");
        let first = setup.generation();
        if ended {
            setup.ends(first);
        }
        let args = resume_of(&setup, first);
        let asked = setup.fixture.write("agent.relaunch", args);
        says_yes(&mut setup, &asked, true);
        let told = setup.launches.lock().unwrap()[1].args.clone();
        let mut told = told;
        if std::env::var("ADE1204_ARM").as_deref() == Ok("without-letter") {
            assert!(
                told.iter()
                    .any(|arg| arg.starts_with("--append-system-prompt=")
                        && arg.contains("ade mail inbox"))
            );
            let prompt = told
                .iter_mut()
                .find(|arg| arg.starts_with("--prompt-interactive="))
                .unwrap();
            assert!(prompt.contains("ade mail inbox"));
            *prompt = "--prompt-interactive=Continue".to_owned();
            eprintln!("ADE-1204 system text retains the words, interactive prompt has no letter");
        }
        assert!(
            told.iter()
                .filter_map(|arg| arg.strip_prefix("--prompt-interactive="))
                .any(|prompt| prompt.contains("ade mail inbox")),
            "the letter did not go with the yes: {told:?}"
        );
        setup.free("after the yes");
        let answered = json!({"type":"system", "subtype":"ui_telemetry", "sessionId":setup.id,
            "systemPayload":{"uiEvent":{"event.name":"qwen-code.api_response",
                "prompt_id":NEXT, "status_code":200, "auth_type":"qwen-subscription"}}});
        let end = json!({"hook_event_name":"Stop"});
        turn(&mut setup, &answered.to_string(), end, "waiting_input");
        setup.writes("Count the columns too");
        setup.free("with the next letter");
        println!("ADE1105 the letter's case is through, ended {ended}");
    }
}

/// One yes is for one start. Until its agent has had a turn, the stop still stands: the next press
/// asks again, the old yes is worth nothing, and the new one starts one agent.
#[test]
fn a_press_after_a_yes_and_no_turn_asks_again() {
    const FIELD: &str = "confirm_unknown_limit";
    for ended in [false, true] {
        let (mut setup, asked) = press("unknown", true, true);
        says_yes(&mut setup, &asked, true);
        let second = setup.generation() + 1;
        if ended {
            setup.ends(second);
        }
        let mut args = resume_of(&setup, second);
        let again = setup.fixture.write("agent.relaunch", args.clone());
        println!("ADE1105 after the yes without a turn, ended {ended}: {again}");
        let offer = asks(&setup, &again, true, 2)["offer_id"].clone();
        let first = &asked["error"]["details"][FIELD]["offer_id"];
        assert_ne!(offer, *first, "{again}");
        args["expect_account_id"] = setup.source.clone();
        args[FIELD] = json!({"offer_id":first, "confirm_extra_charge":true});
        let old = setup.fixture.write("agent.relaunch", args.clone());
        println!("ADE1105 the old yes, ended {ended}: {old}");
        assert_eq!(old["ok"], false, "one yes started two agents: {old}");
        assert_eq!(setup.launches.lock().unwrap().len(), 2, "{old}");
        if !ended {
            let tab = setup.tab();
            let tab = setup.fixture.qw_tab(&tab);
            assert_eq!(tab["state"], "running", "the refused yes ended it: {tab}");
            assert_eq!(tab["generation"], second, "{tab}");
        }
        args[FIELD] = json!({"offer_id":offer, "confirm_extra_charge":true});
        let started = setup.fixture.write("agent.relaunch", args);
        assert_eq!(started["ok"], true, "a fair yes was refused: {started}");
        let tab = setup.tab();
        setup.fixture.qw_wait_generation(&tab, second + 1);
        poll("the third Qwen start", || {
            (setup.launches.lock().unwrap().len() >= 3).then_some(())
        });
        assert_eq!(setup.launches.lock().unwrap().len(), 3, "{started}");
    }
}

/// The letter that went with the yes was worked on, so nothing is left to ask.
#[test]
fn a_press_after_a_letter_was_worked_on_asks_nobody() {
    let mut setup = stopped("unknown", true);
    setup.in_a_team();
    setup.gives("Count the rows");
    let args = resume_of(&setup, setup.generation());
    let asked = setup.fixture.write("agent.relaunch", args);
    says_yes(&mut setup, &asked, true);
    let answered = json!({"type":"system", "subtype":"ui_telemetry", "sessionId":setup.id,
        "systemPayload":{"uiEvent":{"event.name":"qwen-code.api_response",
            "prompt_id":NEXT, "status_code":200, "auth_type":"qwen-subscription"}}});
    let end = json!({"hook_event_name":"Stop"});
    turn(&mut setup, &answered.to_string(), end, "waiting_input");
    let args = resume_of(&setup, setup.generation() + 1);
    let answer = setup.fixture.write("agent.relaunch", args);
    println!("ADE1105 after the letter's good turn: {answer}");
    assert_eq!(answer["ok"], true, "a good turn did not end the stop");
}
