use std::sync::mpsc;

use tokio::time::timeout;

use super::*;
use crate::tasks::mail::delivery_test::Gate;

struct HeldReply {
    wait: Client,
    letter: String,
    gate: Arc<Gate>,
    release: mpsc::Sender<bool>,
}

async fn hold_reply(core: &Core, lead: &mut Agent, team: &Team, bound: Duration) -> HeldReply {
    let (gate, written, release) = Gate::new(lead.role.clone(), bound);
    *core.service().mail.delivery_test.lock().unwrap() = Some(gate.clone());
    lead.mail(core, &team.project);
    let (mut wait, _) = core.capability(&lead.launch).await;
    let answer = wait
        .req(
            "event.wait",
            json!({"for": [{"kind": "mail"}], "wait_ms": 0}),
        )
        .await;
    let result = ok(&answer);
    assert_eq!(result["state"], "met");
    let letter = result["messages"][0]["id"].as_str().unwrap().to_owned();
    timeout(BOUND, written).await.unwrap().unwrap();
    assert!(!lead.listed(core));
    assert_delivery(core, &letter, "queued", 0);
    lead.begins(core, NOTICE).await;
    HeldReply {
        wait,
        letter,
        gate,
        release,
    }
}

fn assert_delivery(core: &Core, letter: &str, state: &str, deliveries: i64) {
    let row: (String, i64) = core
        .db()
        .query_row(
            "SELECT state, deliveries FROM messages WHERE id = ?1",
            [letter],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(row, (state.to_owned(), deliveries));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_that_arrives_before_the_record_uses_the_recorded_mail_count() {
    let core = Core::start(FakeContainment::Cgroup);
    let (mut owner, team) = team(&core).await;
    let mut lead = Agent::start(&core, &mut owner, &team, "lead").await;
    let mut reply = hold_reply(&core, &mut lead, &team, BOUND).await;
    let stop = lead.stops(&core);
    tokio::pin!(stop);
    let text = tokio::select! {
        text = &mut stop => text,
        () = reply.gate.stop_waiting.notified() => {
            reply.release.send(true).unwrap();
            stop.await
        }
    };
    assert_eq!(
        text.as_deref(),
        Some(REQUEST),
        "Stop counted the letter it just received"
    );
    reply.wait.req("core.status", json!({})).await;
    assert_delivery(&core, &reply.letter, "delivered", 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_counts_a_letter_when_the_claim_drops_without_a_record() {
    let core = Core::start(FakeContainment::Cgroup);
    let (mut owner, team) = team(&core).await;
    let mut lead = Agent::start(&core, &mut owner, &team, "lead").await;
    let mut reply = hold_reply(&core, &mut lead, &team, BOUND).await;
    assert_eq!(
        lead.shown(&mut owner).await["unread_mail_count"],
        1,
        "the open claim hid queued mail"
    );
    let stop = lead.stops(&core);
    tokio::pin!(stop);
    let text = tokio::select! {
        text = &mut stop => {
            reply.release.send(false).unwrap();
            text
        }
        () = reply.gate.stop_waiting.notified() => {
            reply.release.send(false).unwrap();
            stop.await
        }
    };
    assert_eq!(
        text.as_deref(),
        Some(ONE_LETTER),
        "the dropped claim hid queued mail"
    );
    reply.wait.req("core.status", json!({})).await;
    assert_delivery(&core, &reply.letter, "queued", 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_answers_with_the_letter_when_the_claim_outlasts_the_bound() {
    let core = Core::start(FakeContainment::Cgroup);
    let (mut owner, team) = team(&core).await;
    let mut lead = Agent::start(&core, &mut owner, &team, "lead").await;
    let mut reply = hold_reply(&core, &mut lead, &team, Duration::from_millis(25)).await;
    let text = lead.stops(&core).await;
    assert_eq!(
        text.as_deref(),
        Some(ONE_LETTER),
        "the timed-out claim hid queued mail"
    );
    timeout(Duration::ZERO, reply.gate.stop_waiting.notified())
        .await
        .unwrap();
    assert_delivery(&core, &reply.letter, "queued", 0);
    reply.release.send(true).unwrap();
    reply.wait.req("core.status", json!({})).await;
    assert_delivery(&core, &reply.letter, "delivered", 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_after_the_record_needs_no_delivery_wait() {
    let core = Core::start(FakeContainment::Cgroup);
    let (mut owner, team) = team(&core).await;
    let mut lead = Agent::start(&core, &mut owner, &team, "lead").await;
    let mut reply = hold_reply(&core, &mut lead, &team, BOUND).await;
    reply.release.send(true).unwrap();
    reply.wait.req("core.status", json!({})).await;
    assert_delivery(&core, &reply.letter, "delivered", 1);
    assert_eq!(lead.stops(&core).await.as_deref(), Some(REQUEST));
    assert!(
        timeout(Duration::ZERO, reply.gate.stop_waiting.notified())
            .await
            .is_err()
    );
}
