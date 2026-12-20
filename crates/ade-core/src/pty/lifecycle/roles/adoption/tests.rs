use super::*;
use crate::wire::agents::ResumeFromSession;

#[test]
fn a_fresh_adoption_requires_an_explicit_null_session_id() {
    let mut args = json!({
        "terminal_id": "01a254bc-f780-7002-8002-5eed0000000a",
        "expect_generation": 1,
        "confirm_stop": true,
        "session_id": null,
    });
    let request: ResumeFromSession = serde_json::from_value(args.clone()).unwrap();
    assert_eq!(request.session_id, None);

    args.as_object_mut().unwrap().remove("session_id");
    assert!(serde_json::from_value::<ResumeFromSession>(args).is_err());
}

#[test]
fn a_transcript_written_after_an_empty_preview_requires_a_new_confirmation() {
    let client = AccountClient::ClaudeCode;
    let id = "78d517ba-5761-4e1e-9929-70ceefcdbb01";
    assert!(require_expected((client, None), (client, None)).is_ok());
    assert!(require_expected((client, Some(id)), (client, Some(id))).is_ok());

    let failure = require_expected((client, Some(id)), (client, None)).unwrap_err();
    assert_eq!(failure.code, ErrorCode::NotResumable);
    assert_eq!(failure.details["reason"], "adoption_source_changed");

    let failure =
        require_expected((client, Some(id)), (AccountClient::Codex, Some(id))).unwrap_err();
    assert_eq!(failure.details["reason"], "adoption_source_changed");
}
