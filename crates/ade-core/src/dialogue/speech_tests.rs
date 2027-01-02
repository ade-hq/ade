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

#[test]
fn recorded_claude_attachment_carries_the_final_reply_ancestry() {
    let transcript = include_str!("../../tests/fixtures/claude/recorded-dialogue.jsonl");
    let mut state = Claude::default();
    let mut offset = 0;
    for line in transcript.split_inclusive('\n') {
        let row: Value = serde_json::from_str(line).unwrap();
        state.row(&row, offset, "6b1f0a52-3c1e-4c5e-9d6a-2f0b7d1c8e11");
        offset += line.len() as u64;
    }
    let root = Uuid::parse_str("4464650d-c11c-4e64-a88f-9d7af2cebd94").unwrap();
    let reply = state.finished.get(&root).and_then(Option::as_ref).unwrap();
    assert_eq!(reply.text, "The command printed its line.");
    let row: Value =
        serde_json::from_str(transcript[reply.offset as usize..].lines().next().unwrap()).unwrap();
    assert_eq!(row["uuid"], "6f063ccb-150e-4522-a0d7-2ea5565ec85c");
}

#[test]
fn speech_pack_management_and_preview_require_the_desktop_owner() {
    use crate::{
        ipc::{Caller, control::grants::coarse},
        wire::{
            common::{AuthScheme, ErrorCode, Principal, PrincipalKind},
            control::ControlSet,
        },
    };

    let owner = Principal {
        kind: PrincipalKind::Owner,
        via: AuthScheme::Peer,
        role_id: None,
        project_id: None,
        generation: None,
        device_id: None,
        set: None,
        session: None,
    };
    let phone = Principal {
        kind: PrincipalKind::Phone,
        via: AuthScheme::PhoneSession,
        device_id: Some(Uuid::now_v7().to_string()),
        ..owner.clone()
    };
    let role_id = Uuid::now_v7().to_string();
    let role = Principal {
        kind: PrincipalKind::Role,
        via: AuthScheme::RoleCapability,
        role_id: Some(role_id.clone()),
        set: Some(ControlSet::Pm),
        ..owner.clone()
    };
    let cli = Principal {
        kind: PrincipalKind::Cli,
        ..owner.clone()
    };
    let refused = [
        (Caller::Owner, phone),
        (
            Caller::Role {
                role_id,
                terminal_id: Uuid::now_v7().to_string(),
                generation: 1,
                seat: ControlSet::Pm,
            },
            role,
        ),
        (
            Caller::Cli {
                project_id: None,
                seat: None,
                session: None,
            },
            cli,
        ),
    ];
    for (op, args) in [
        (
            "speech.download",
            json!({"voice":"supertonic-3-m1", "licence_revision":"a".repeat(40)}),
        ),
        ("speech.cancel_download", json!({"voice":"supertonic-3-m1"})),
        ("speech.delete", json!({"voice":"supertonic-3-m1"})),
        (
            "speech.speak",
            json!({"preview":{"voice":"supertonic-3-m1","language":"en"}}),
        ),
    ] {
        let request =
            serde_json::from_value(json!({"t":"req","id":1,"op":op,"args":args})).unwrap();
        assert!(coarse(&Caller::Owner, &owner, op, &request, true).is_ok());
        for (caller, principal) in &refused {
            let error = coarse(caller, principal, op, &request, true).unwrap_err();
            assert_eq!(error.code, ErrorCode::PermissionDenied, "{op}");
            assert_eq!(error.details["reason"], "owner_only", "{op}");
        }
    }
}
