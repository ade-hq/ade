//! A person's press on a Qwen Code account after its subscription's 402. adehq has no way to ask Qwen
//! Code for its limits, so the press puts a question at once where work may cost money.

use super::*;

/// `cleared`: another agent's turn on the account ended well since, which takes away the reading that
/// the 402 left (accounts.md 4.1). The stopped agent still stands at its limit.
fn press(overage: &str, resume: bool, cleared: bool) -> (Setup, Value) {
    let mut setup = at_limit(false, false);
    let terms = json!({"account_id":setup.source, "overage":overage});
    ok(setup.fixture.read("account.update", terms));
    if cleared {
        let forget = "DELETE FROM account_readings WHERE account_id = ?1";
        let id = setup.source.as_str().unwrap();
        assert_eq!(setup.fixture.db().execute(forget, [id]).unwrap(), 1);
    }
    let answer = if resume {
        let args = resume_of(&setup, setup.generation());
        setup.fixture.write("agent.relaunch", args)
    } else {
        let mode = json!({"project_id":setup.fixture.project, "mode":"team"});
        ok(setup.fixture.read("project.set_agent_mode", mode));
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

#[test]
fn a_press_after_a_402_puts_the_question_where_work_may_cost_money() {
    for resume in [true, false] {
        for cleared in [false, true] {
            let (setup, answer) = press("unknown", resume, cleared);
            assert_eq!(answer["ok"], false, "started without a question: {answer}");
            assert_eq!(setup.launches.lock().unwrap().len(), 1, "{answer}");
            let field = if cleared {
                "confirm_unknown_limit"
            } else {
                "confirm_full_limit"
            };
            let offer = &answer["error"]["details"][field];
            assert_eq!(offer["may_charge_extra"], true, "{answer}");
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

/// The stop ends with a good turn of the agent that came to it: one yes, that turn, and the next
/// press asks nobody.
#[test]
fn a_press_after_a_yes_and_a_good_turn_of_that_agent_asks_nobody() {
    const NEXT: &str = "00000000-0000-4000-8000-000000000003########1";
    for cleared in [false, true] {
        let (mut setup, asked) = press("unknown", true, cleared);
        let details = &asked["error"]["details"];
        let (field, mut yes) = if cleared {
            let field = "confirm_unknown_limit";
            (field, json!({"offer_id":details[field]["offer_id"]}))
        } else {
            let field = "confirm_full_limit";
            (field, json!({"read_at":details[field]["read_at"]}))
        };
        assert!(
            details[field].is_object(),
            "started without a question: {asked}"
        );
        yes["confirm_extra_charge"] = json!(true);
        let first = setup.generation();
        let mut args = resume_of(&setup, first);
        args[field] = yes;
        args["expect_account_id"] = setup.source.clone();
        ok(setup.fixture.write("agent.relaunch", args));
        let (tab, record, id) = (setup.tab(), setup.record(), setup.id.clone());
        setup.fixture.qw_wait_generation(&tab, first + 1);
        setup.resumed(first + 1, &record);
        poll("the resumed session", || {
            let listed = setup.fixture.qw_tab(&tab);
            (listed["agent"]["session"]["verification"] == "verified").then_some(())
        });

        // The good turn, with the answer of the subscription in the session's record.
        let answered = json!({"type":"system", "subtype":"ui_telemetry", "sessionId":id,
            "systemPayload":{"uiEvent":{"event.name":"qwen-code.api_response",
                "prompt_id":NEXT, "status_code":200, "auth_type":"qwen-subscription"}}});
        let before = fs::read_to_string(&record).unwrap();
        fs::write(&record, format!("{}\n{answered}\n", before.trim_end())).unwrap();
        for event in ["UserPromptSubmit", "Stop"] {
            let payload = json!({"hook_event_name":event, "session_id":id, "prompt_id":NEXT});
            setup.fixture.qw_report(&tab, first + 1, event, payload);
        }
        poll("the good turn", || {
            let listed = setup.fixture.qw_tab(&tab);
            (listed["agent"]["state"] == "waiting_input").then_some(())
        });

        let args = resume_of(&setup, first + 1);
        let answer = setup.fixture.write("agent.relaunch", args);
        println!("ADE1105 after a good turn of Qwen Code, cleared {cleared}: {answer}");
        assert_eq!(answer["ok"], true, "a good turn did not end the stop");
        poll("the start", || {
            (setup.launches.lock().unwrap().len() == 3).then_some(())
        });
    }
}
