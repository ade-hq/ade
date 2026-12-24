//! A letter to an agent that stands idle in the official client (docs/contracts/tasks.md 3.3).
use super::*;

/// Only the core's notice says this.
const NOTICE: &str = "ade mail inbox";
const LETTER: &str = "the fence is painted";

/// The person's connection, with what a team and its mail need beside the bench's own.
fn owner(bench: &Bench) -> Link {
    let features = [&FEATURES[..], &["control", "tasks"]].concat();
    Link::open_with(&bench.core.platform, &features).unwrap()
}

/// A lead whose first turn is over.
fn lead(bench: &mut Bench, prompt: &str) -> Project {
    let project = bench.project("one");
    bench.becomes_a_team(&project);
    let role = json!({"role": {"key": "lead", "title": "Lead"}, "control": {"set": "lead"}});
    let args = bench.start_args(&project, &format!("{prompt} begin"), role);
    owner(bench).write("agent.start", args);
    bench.finished(&project, prompt, 1);
    project
}

fn letter(bench: &mut Bench, project: &Project) {
    let to = json!({"kind": "role", "role_id": bench.role(project)["id"]});
    // `Link::request` reads no request about mail.
    let sent = owner(bench).exchange(&json!({
        "t": "req", "id": 1, "op": "mail.send", "op_id": Uuid::now_v7(),
        "args": {"project_id": project.id, "to": to, "text": LETTER},
    }));
    assert_eq!(sent["ok"], true, "{sent}");
}

/// Event: a lead has ended its turn, and a worker's hand-in lies there until a person types in the
/// lead's tab.
#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_letter_wakes_an_idle_agent_once_and_the_client_shows_one_line_of_it() {
    let mut bench = Bench::start(vec![
        says("ALPHA", "the first answer", FEW),
        says(NOTICE, "the mail is read", FEW),
    ]);
    let project = lead(&mut bench, "ALPHA");
    letter(&mut bench, &project);
    bench.finished(&project, NOTICE, 1);
    bench.until("the client shows the answer", |bench| {
        bench.shown(&project, "the mail is read") == 1
    });
    assert_eq!(bench.shown(&project, "adehq: unread mail"), 1);
    assert_eq!(bench.shown(&project, NOTICE), 0, "the agent's own line");
    let request = bench.newest_request(NOTICE);
    assert!(request.contains("You have 1 unread message"), "{request}");
    assert!(!request.contains(LETTER), "{request}");
    // The agent did not read the letter, and it is not told of it again.
    thread::sleep(SETTLED);
    assert_eq!(bench.requests(NOTICE).len(), 1);
}

/// Event: the person begins a message to the lead and goes away, and then a letter comes.
#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_letter_wakes_an_agent_beside_a_draft_that_stays_as_it_was() {
    const DRAFT: &str = "BRAVO half a line";
    let mut bench = Bench::start(vec![
        says("ALPHA", "the first answer", FEW),
        says(NOTICE, "the mail is read", FEW),
        says("BRAVO", "the third answer", FEW),
    ]);
    let project = lead(&mut bench, "ALPHA");
    bench.presses(&project, &format!("\x15{DRAFT}"), DRAFT);
    letter(&mut bench, &project);
    bench.finished(&project, NOTICE, 1);
    bench.until("the client shows the answer", |bench| {
        bench.shown(&project, "the mail is read") == 1
    });
    assert_eq!(bench.shown(&project, DRAFT), 1, "it stands in the line");
    assert!(bench.requests("BRAVO").is_empty(), "nobody sent it");

    bench.types(&project, "\r");
    bench.finished(&project, "BRAVO", 1);
    let request = bench.requests("BRAVO").pop().unwrap();
    let messages = request["messages"].as_array().unwrap();
    let newest = messages.iter().rfind(|message| message["role"] == "user");
    let content = &newest.unwrap()["content"];
    assert!(
        content == DRAFT || content[0]["text"] == DRAFT,
        "it went out as it was typed: {content}"
    );
}
