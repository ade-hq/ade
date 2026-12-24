//! A letter to an agent that stands idle in the official client (docs/contracts/tasks.md 3.3).
use super::*;

/// Only the core's notice says this.
const NOTICE: &str = "ade mail inbox";
const LETTER: &str = "the fence is painted";
/// What the client shows of it.
const LINE: &str = "adehq: unread mail";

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
    assert_eq!(bench.shown(&project, LINE), 1);
    let tab = bench.tab(&project);
    let rows = screen(&bench.core.platform, &tab);
    let at = |text: &str| rows.iter().position(|row| row.contains(text));
    let order = [at("the first answer"), at(LINE), at("the mail is read")];
    assert!(order.is_sorted() && order[0].is_some(), "{rows:#?}");
    assert_eq!(bench.shown(&project, NOTICE), 0, "the agent's own line");
    let request = bench.newest_request(NOTICE);
    assert!(request.contains("You have 1 unread message"), "{request}");
    assert!(!request.contains(LETTER), "{request}");
    // The agent did not read the letter, and it is not told of it again.
    thread::sleep(SETTLED);
    assert_eq!(bench.requests(NOTICE).len(), 1);
}

/// Event: the person says no to a request of the lead in the client's window, and a letter comes
/// before they have typed what to do instead.
#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_letter_after_a_no_wakes_the_agent_once_and_not_before_ten_seconds() {
    let mut bench = Bench::start(vec![
        says("ALPHA", "the first answer", FEW),
        calls("BRAVO", "read", json!({"path": ".env"}), FEW),
        says(NOTICE, "the mail is read", FEW),
    ]);
    let project = lead(&mut bench, "ALPHA");
    bench.sends(&project, "BRAVO read the settings");
    bench.until("the client asks", |bench| {
        bench.shown(&project, "Permission required") > 0
            && bench.state(&project) == "waiting_approval"
    });
    let refused = Instant::now();
    bench.types(&project, "\x1b");
    let mut ended = Value::Null;
    bench.until("the refusal ends the turn", |bench| {
        let agent = bench.tab(&project)["agent"].clone();
        ended = agent["idle_confirmed_at"].clone();
        agent["state"] == "waiting_input" && ended.is_string()
    });
    letter(&mut bench, &project);
    bench.until("the letter wakes the agent", |bench| {
        !bench.requests(NOTICE).is_empty()
    });
    let after = refused.elapsed();
    assert!(after >= Duration::from_secs(10), "after {after:?}");
    // Until then the tab still stands with the end of the refused turn and its error.
    bench.until("the woken turn has ended", |bench| {
        bench.tab(&project)["agent"]["idle_confirmed_at"].as_str() > ended.as_str()
    });
    bench.finished(&project, NOTICE, 1);
    thread::sleep(SETTLED);
    assert_eq!(bench.requests(NOTICE).len(), 1);
    assert_eq!(bench.requests("BRAVO").len(), 1, "the no was a no");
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

/// Event: the person has begun a message to the lead and left the computer. A letter wakes the
/// lead, it asks for something, they say no on the phone, and then the next letter comes.
#[test]
#[ignore = "needs the official OpenCode build; opencode-real.yml runs it"]
fn a_letter_after_a_no_on_the_phone_waits_ten_seconds_and_the_draft_stays() {
    const DRAFT: &str = "BRAVO half a line";
    const FIRST: &str = "You have 1 unread message";
    const SECOND: &str = "You have 2 unread messages";
    let mut bench = Bench::start(vec![
        says("ALPHA", "the first answer", FEW),
        calls(FIRST, "read", json!({"path": ".env"}), FEW),
        says(SECOND, "the mail is read", FEW),
    ]);
    let project = lead(&mut bench, "ALPHA");
    bench.presses(&project, &format!("\x15{DRAFT}"), DRAFT);
    letter(&mut bench, &project);
    let shown = bench.question(&project);
    assert_eq!(shown["text"], ".env", "{shown}");

    let refused = Instant::now();
    bench.answered(&project, &shown, "reject");
    letter(&mut bench, &project);
    bench.until("the next letter wakes the agent", |bench| {
        !bench.requests(SECOND).is_empty()
    });
    let after = refused.elapsed();
    assert!(after >= Duration::from_secs(10), "after {after:?}");
    bench.until("the client shows the answer", |bench| {
        bench.shown(&project, "the mail is read") == 1
    });
    assert_eq!(bench.requests(SECOND).len(), 1);
    assert_eq!(bench.requests(FIRST).len(), 1, "the no was a no");
    assert_eq!(bench.shown(&project, DRAFT), 1, "it stands in the line");
    assert!(bench.requests("BRAVO").is_empty(), "nobody sent it");
}
