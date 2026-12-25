//! What the person sees when the line to OpenCode begins no turn, or is never sent
//! (docs/contracts/waiting.md 2, `unread`).
use super::*;

const MINUTE: i64 = 60_000;

impl Lead {
    /// What the tab waits with after the core's look at it at this time.
    async fn waits_at(&self, at: i64) -> Value {
        let service = self.core.service();
        service.pty.test_look_for_wait(&service, &self.terminal, at);
        let features: Vec<_> = FEATURES.iter().copied().chain(["unread_wait"]).collect();
        let (mut window, _) = self.core.hello(self.core.owner_pid, None, &features).await;
        let list = window.req("terminal.list", json!({})).await;
        let tabs = ok(&list)["terminals"].as_array().unwrap();
        let tab = tabs.iter().find(|tab| tab["id"] == self.terminal.as_str());
        tab.unwrap()["waits"]["reason"].clone()
    }
}

/// Event: OpenCode takes the line and begins no turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_line_that_begins_no_turn_within_a_minute_leaves_the_letter_to_the_person() {
    if !starts() {
        return;
    }
    let lead = Lead::idle().await;
    let before = now();
    lead.letter();
    lead.later(QUIET);
    lead.hears(1).await;
    // The core has a minute from the letter on, however long the agent was idle before.
    assert_eq!(lead.waits_at(before + MINUTE - 1).await, Value::Null);
    assert_eq!(lead.waits_at(now() + MINUTE).await, "unread");
    lead.begins().await;
    assert_eq!(lead.waits_at(now() + MINUTE).await, Value::Null);
}

/// Event: the person stops the lead with Escape and goes away, and then a worker hands in. The core
/// sends no line after a stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_letter_after_a_persons_stop_is_shown_since_no_line_brings_it() {
    if !starts() {
        return;
    }
    let lead = Lead::start().await;
    lead.turn("interrupted").await;
    lead.letter();
    lead.later(QUIET);
    lead.hears_no_more_than(0).await;
    assert_eq!(lead.waits_at(now() + MINUTE).await, "unread");
}
