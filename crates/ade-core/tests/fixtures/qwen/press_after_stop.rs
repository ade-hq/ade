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
        let args = json!({"role_id":setup.first["role"]["id"], "session":"resume",
            "expect_generation":setup.generation(), "grace_ms":0});
        setup.fixture.write("agent.relaunch", args)
    } else {
        let mut args = setup.fixture.start_args();
        args["client"] = json!("qwen_code");
        args["account_id"] = setup.source.clone();
        args["role"] = json!({"key":"other", "title":"Other"});
        setup.fixture.write("agent.start", args)
    };
    println!("ADE1105 {overage}, resume {resume}, cleared {cleared}: {answer}");
    (setup, answer)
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
