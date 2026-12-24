use super::Core;
use crate::agents::introduction::MAX_CHARS;
use ade_platform::fake::FakeContainment;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const TEXT: &str = "Ты единственный агент \"проекта\".\nask in this terminal";

fn answers(mode: &str, introduction: Option<&str>) -> Value {
    let key = if mode == "single" { "agent" } else { "pm" };
    let mut role = json!({"key": key, "title": "Agent", "client": "claude_code", "start": "later"});
    if let Some(text) = introduction {
        role["introduction"] = json!(text);
    }
    json!({"args": {
        "name": "Shop", "key": "shop", "code": {"kind": "new"}, "agent_mode": mode, "roles": [role],
    }})
}

/// The reason the plan gives against the text, if any.
fn refusal(result: &Value) -> Option<&str> {
    result["plan"]["problems"]
        .as_array()
        .unwrap()
        .iter()
        .find(|problem| problem["pointer"] == "/roles/0/introduction")
        .map(|problem| {
            assert_eq!(problem["code"], "invalid_argument");
            problem["details"]["reason"].as_str().unwrap()
        })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_plan_takes_an_introduction_for_one_agent_only() {
    let core = Core::start(FakeContainment::Cgroup);
    let mut owner = core.owner().await;
    let mut hashes = Vec::new();
    for introduction in [None, Some(TEXT), Some("Another text")] {
        let response = owner
            .req("project.plan", answers("single", introduction))
            .await;
        let result = super::ok(&response);
        assert_eq!(refusal(result), None, "{result}");
        let sha = introduction.map(|text| {
            Sha256::digest(text.as_bytes())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        });
        assert_eq!(
            result["plan"]["roles"][0]["introduction_sha256"].as_str(),
            sha.as_deref()
        );
        assert!(!result.to_string().contains("единственный"));
        hashes.push(result["plan_hash"].clone());
    }
    // The person's yes binds to the text.
    assert_ne!(hashes[0], hashes[1]);
    assert_ne!(hashes[1], hashes[2]);

    let longest = "ы".repeat(MAX_CHARS);
    let long = "ы".repeat(MAX_CHARS + 1);
    for (mode, text, reason) in [
        ("single", longest.as_str(), None),
        ("single", long.as_str(), Some("length")),
        ("single", " \n", Some("length")),
        ("single", "a\0b", Some("characters")),
        ("team", TEXT, Some("single_only")),
    ] {
        let response = owner.req("project.plan", answers(mode, Some(text))).await;
        assert_eq!(refusal(super::ok(&response)), reason, "{mode}");
    }
}
