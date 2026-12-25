use super::*;

const SESSION: &str = "/api/session/ses_fixture";

fn pending() -> Value {
    serde_json::from_str(include_str!(
        "../../../tests/fixtures/opencode/v2/pending.json"
    ))
    .unwrap()
}

fn ids(question: &Question) -> Vec<&str> {
    let choices = question.choices.iter();
    choices.map(|(choice, _)| choice.id.as_str()).collect()
}

/// Event: a long command waits, and the request names only a part of it. Nobody allows what they
/// could not see.
#[test]
fn a_permission_shows_the_whole_call_or_has_no_buttons() {
    let records = pending();
    let shell = records["required"].clone();
    let read = records["read"].clone();
    let mut later = read.clone();
    later["source"]["messageID"] = json!("msg_later");
    let open = [shell.clone(), read.clone(), later];
    let command = "cd build && touch marker";

    let asked = |input| Question::permission(&shell, &open, input).unwrap();
    let question = asked(Ok(json!({"command": command, "timeout": 1000})));
    assert_eq!(ids(&question), ["once", "reject"]);
    assert_eq!(question.others, 1, "the later message is not closed");
    let reply = question.reply("once").unwrap();
    let id = shell["id"].as_str().unwrap();
    assert_eq!(reply.route, format!("{SESSION}/permission/{id}/reply"));
    assert_eq!(reply.body, json!({"decision": "once"}));
    assert!(question.reply("always").is_none());
    let shown = question.shown("wait".into());
    assert_eq!(shown.id, "wait");
    assert_eq!(shown.tool.as_deref(), Some("shell"));
    assert_eq!(shown.text, command);
    assert!(!shown.cut);

    for input in [Ok(Value::Null), Err(io::ErrorKind::NotFound.into())] {
        let failed = input.is_err();
        let question = asked(input);
        assert_eq!(question.text, "touch marker");
        assert!(question.choices.is_empty());
        assert_eq!(question.unread, failed);
    }
    let question = asked(Ok(json!({"command": "é".repeat(MAX_TEXT)})));
    assert!(question.cut && question.choices.is_empty());
    assert_eq!(question.text.len(), MAX_TEXT);

    // The file stands there once, and nothing else of the call is left out.
    for (input, text) in [
        (json!({"path": ".env"}), ".env"),
        (
            json!({"path": ".env", "limit": 5}),
            ".env\n\n{\n  \"limit\": 5\n}",
        ),
        (
            json!({"new": ".env", "path": ".env"}),
            ".env\n\n{\n  \"path\": \".env\"\n}",
        ),
        (json!({}), ".env"),
    ] {
        let question = Question::permission(&read, &open, Ok(input)).unwrap();
        assert_eq!(question.text, text);
        assert_eq!(ids(&question), ["once", "reject"]);
    }
}

#[test]
fn only_one_question_of_the_model_with_one_answer_has_buttons() {
    let records = pending();
    let question = Question::form(&records["question"]).unwrap();
    assert_eq!(question.text, "Which colour should the button have?");
    assert_eq!(ids(&question), ["option_1", "option_2"]);
    let (first, _) = &question.choices[0];
    assert_eq!(first.label.as_deref(), Some("Blue"));
    assert_eq!(first.detail.as_deref(), Some("As the header"));
    let reply = question.reply("option_2").unwrap();
    let id = records["question"]["id"].as_str().unwrap();
    assert_eq!(reply.route, format!("{SESSION}/form/{id}/reply"));
    assert_eq!(reply.body, json!({"answer": {"q0": "Green"}}));
    assert!(question.reply("option_3").is_none());

    let field = records["question"]["fields"][0].clone();
    let with = |fields: Value| {
        let mut form = records["question"].clone();
        form["fields"] = fields;
        form
    };
    let mut several = field.clone();
    several["type"] = json!("multiselect");
    let mut many = field.clone();
    many["options"] = json!(vec![field["options"][0].clone(); MAX_CHOICES + 1]);
    let mut wordy = field.clone();
    wordy["options"][1]["description"] = json!("x".repeat(MAX_TEXT));
    for (form, text) in [
        (
            records["search"].clone(),
            "Allow OpenCode to search the web for up-to-date information?",
        ),
        (records["elicitation"].clone(), "fixture-server"),
        (
            with(json!([field, field])),
            "Which colour should the button have?\nWhich colour should the button have?",
        ),
        (
            with(json!([several])),
            "Which colour should the button have?",
        ),
        (with(json!([many])), "Which colour should the button have?"),
        (with(json!([wordy])), "Which colour should the button have?"),
    ] {
        let question = Question::form(&form).unwrap();
        assert!(question.choices.is_empty(), "{form}");
        assert_eq!(question.text, text);
    }
}
