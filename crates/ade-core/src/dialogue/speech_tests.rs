use serde_json::json;

use super::*;

fn codex_event(kind: &str, turn: &str, last: Option<&str>) -> Value {
    json!({
        "type": "event_msg",
        "payload": {
            "type": kind,
            "turn_id": turn,
            "root_turn_id": "root",
            "turn_attribution": { "parent_turn_id": if turn == "root" { None } else { Some("root") } },
            "last_agent_message": last
        }
    })
}

fn codex_answer(text: &str) -> Value {
    json!({
        "type": "response_item",
        "payload": {
            "type": "message",
            "role": "assistant",
            "phase": "final_answer",
            "content": [{ "type": "output_text", "text": text }]
        }
    })
}

#[test]
fn completed_root_turn_resolves_the_recorded_text_past_the_display_limit() {
    let text = format!(
        "{}The final line is here.",
        "A synthetic sentence. ".repeat(400)
    );
    let mut turn = Codex::default();
    assert!(
        turn.row(&codex_event("task_started", "root", None), 0)
            .is_none()
    );
    assert!(turn.row(&codex_answer(&text), 120).is_none());
    let reply = turn
        .row(&codex_event("task_complete", "root", Some(&text)), 9_999)
        .unwrap();
    assert_eq!(reply.offset, 120);
    assert_eq!(reply.n, 0);
    assert!(reply.text.len() > super::super::MESSAGE_CHARS);
    assert_eq!(reply.text, text);
}

#[test]
fn incomplete_ambiguous_child_and_failed_turns_do_not_resolve() {
    let text = "The build passed.";
    let answer = codex_answer(text);
    for (turn, last, middle) in [
        ("root", None, None),
        ("root", Some("A rewritten answer."), None),
        ("child", Some(text), None),
        ("root", Some(text), Some(answer.clone())),
        (
            "root",
            Some(text),
            Some(json!({"type": "response_item", "payload": {"type": "function_call"}})),
        ),
        (
            "root",
            Some(text),
            Some(codex_event("turn_aborted", "root", None)),
        ),
        ("root", Some(text), Some(codex_event("error", "root", None))),
    ] {
        let mut state = Codex::default();
        state.row(&codex_event("task_started", turn, None), 0);
        state.row(&answer, 64);
        if let Some(row) = middle {
            state.row(&row, 96);
        }
        assert!(
            state
                .row(&codex_event("task_complete", turn, last), 128)
                .is_none()
        );
    }
}

#[test]
fn claude_candidate_has_a_bound_root_user_and_one_final_assistant_row() {
    let session = Uuid::now_v7().to_string();
    let user = Uuid::now_v7();
    let assistant = Uuid::now_v7();

    let prompt = json!({
        "sessionId": session,
        "uuid": user,
        "type": "user",
        "isSidechain": false,
        "message": {"content": "What passed?"}
    });
    let answer = json!({
        "sessionId": session,
        "uuid": assistant,
        "parentUuid": user,
        "type": "assistant",
        "isSidechain": false,
        "message": {
            "stop_reason": "end_turn",
            "content": [{"type": "text", "text": "The build passed."}]
        }
    });

    let mut state = Claude::default();
    state.row(&answer, 120, &session);
    assert!(state.finished.is_empty());
    state.row(&prompt, 0, &session);
    state.row(&answer, 120, "another session");
    assert!(state.finished.is_empty());
    state.row(&answer, 120, &session);
    let reply = state.finished.get(&user).and_then(Option::as_ref).unwrap();
    assert_eq!(reply.offset, 120);
    assert_eq!(reply.text, "The build passed.");
    let mut second = answer;
    second["uuid"] = json!(Uuid::now_v7());
    second["parentUuid"] = json!(assistant);
    state.row(&second, 240, &session);
    assert!(state.finished.get(&user).is_some_and(Option::is_none));
}
