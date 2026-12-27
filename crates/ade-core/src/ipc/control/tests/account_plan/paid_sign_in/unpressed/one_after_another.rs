//! The client of one account does not say for long who is signed in, and an agent waits for it. The
//! other starts of the project do not wait with it (docs/contracts/accounts.md 3.4).
use super::*;

/// An agent has asked for a start, and the client of its account is asked and stays silent.
struct Asked {
    answer: tokio::task::JoinHandle<Value>,
}

impl Asked {
    async fn begins(
        case: &Case,
        mut by: Client,
        (op, args): (&'static str, Value),
        account: &Account,
    ) -> Self {
        *case.answer.lock().unwrap() = Some(HELD);
        let before = asked_who(account);
        let answer = tokio::spawn(async move { by.mutation(op, args, Uuid::now_v7()).await });
        wait("the question to the client", || {
            (asked_who(account) > before).then_some(())
        })
        .await;
        Self { answer }
    }

    /// The client says at last that a plan pays.
    async fn ends(self, case: &Case) -> Value {
        *case.answer.lock().unwrap() = Some("claude.ai");
        tokio::time::timeout(BOUND, self.answer)
            .await
            .expect("the answer to the start that waited")
            .unwrap()
    }
}

/// What the person asks for beside it is answered while that client is still silent.
async fn meanwhile(mut person: Client, op: &'static str, args: Value, waits: &str) -> Value {
    let answer = tokio::spawn(async move { person.mutation(op, args, Uuid::now_v7()).await });
    answer.await.expect(waits)
}

fn named(case: &Case, key: &str, account: &Account) -> Value {
    json!({"project_id": case.project, "client": account.client,
        "role": {"key": key, "title": key}, "account_id": account.id,
        "cwd": {"kind": "project"}, "control": {"set": "worker"}})
}

/// The agent `worker` once more, on the account that the person chose for it.
fn again(case: &Case) -> Value {
    json!({"project_id": case.project, "client": case.own.client,
        "role": {"key": "worker", "title": "worker"}, "cwd": {"kind": "project"},
        "control": {"set": "worker"}})
}

/// Event: the person starts another agent of the project meanwhile.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_does_not_wait_for_the_client_of_another_agents_account() {
    for road in [Road::NamedForANewAgent, Road::Resumed] {
        let (case, lead, role) = chosen(AccountClient::ClaudeCode, road, Now::Plan).await;
        let person = case.core.owner().await;
        let (silent, free) = (road.account(&case), &case.other);
        let (asks, free) = if road == Road::Resumed {
            let resumes = role.args(1, json!({"session": "resume"}));
            (("agent.relaunch", resumes), free)
        } else {
            (("agent.start", named(&case, "waits", silent)), &case.own)
        };
        let waits = Asked::begins(&case, lead, asks, silent).await;

        let args = named(&case, "mine", free);
        let late = "the person's start waits for the client of another account";
        let answer = meanwhile(person, "agent.start", args, late).await;
        assert_account(ok(&answer), free);
        last_launch(&case.core);
        assert!(!waits.answer.is_finished(), "{road:?}");

        let answer = waits.ends(&case).await;
        assert_account(ok(&answer), silent);
        last_launch(&case.core);
        case.nobody_launched();
        let places =
            "SELECT count(*), count(DISTINCT position) FROM terminals WHERE project_id = ?1";
        let places: (i64, i64) = (case.core.db())
            .query_row(places, [&case.project], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .unwrap();
        assert_eq!(places.0, places.1, "{road:?}: two tabs have one place");
    }
}

/// Event: the person chooses another account for the agent while the client of the first one is asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_choice_made_while_the_client_is_asked_is_the_one_that_pays() {
    let road = Road::StartedAgain;
    let (case, lead, role) = chosen(AccountClient::ClaudeCode, road, Now::Plan).await;
    let waits = Asked::begins(&case, lead, ("agent.start", again(&case)), &case.own).await;
    let before = asked_who(&case.other);
    super::super::super::choice::choose(&case.core, &role.started["role"]["id"], &case.other);

    let answer = waits.ends(&case).await;
    assert_account(ok(&answer), &case.other);
    assert!(
        asked_who(&case.other) > before,
        "nobody asked who pays there"
    );
    last_launch(&case.core);
    case.nobody_launched();
}

/// How the lead asks for the agent `worker`, how the person ends it, and what the lead then hears.
const ENDS: [(Road, &str, &str); 3] = [
    (Road::StartedAgain, "agent.stop", "interrupted"),
    (Road::StartedAgain, "role.remove", "not_found"),
    (Road::Resumed, "agent.stop", "interrupted"),
];

fn asked_for(case: &Case, road: Road, role: &Working) -> (&'static str, Value) {
    if road == Road::Resumed {
        let resumes = role.args(1, json!({"session": "resume"}));
        ("agent.relaunch", resumes)
    } else {
        ("agent.start", again(case))
    }
}

fn ended_by(op: &str, role: &Working) -> Value {
    if op == "agent.stop" {
        stop(&role.started)
    } else {
        json!({"role_id": role.started["role"]["id"]})
    }
}

/// Event: the person stops the agent while its client is asked, or removes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_while_the_client_is_asked_wins_over_the_start() {
    for (road, op, refusal) in ENDS {
        let (case, lead, role) = chosen(AccountClient::ClaudeCode, road, Now::Plan).await;
        let asks = asked_for(&case, road, &role);
        let person = case.core.owner().await;
        let waits = Asked::begins(&case, lead, asks, &case.own).await;
        let args = ended_by(op, &role);
        ok(&meanwhile(person, op, args, "the stop waits for the client").await);

        let answer = waits.ends(&case).await;
        assert_eq!(answer["error"]["code"], refusal, "{road:?}, {op}: {answer}");
        case.nobody_launched();
    }
}

/// Event: the person chooses another account while the first one's client is asked, or another title
/// for an agent that goes on with its conversation, so the start is to choose again. Before it does,
/// they stop the agent or remove it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_before_the_start_chooses_again_wins_over_it() {
    for (road, op, refusal) in ENDS {
        let (case, lead, role) = chosen(AccountClient::ClaudeCode, road, Now::Plan).await;
        let asks = asked_for(&case, road, &role);
        let person = case.core.owner().await;
        let waits = Asked::begins(&case, lead, asks, &case.own).await;
        let gate = case.core.service().pty.park_choice();
        let id = &role.started["role"]["id"];
        if road == Road::Resumed {
            // Another account would have the conversation moved, which is a road of its own.
            let title = "UPDATE roles SET title = 'renamed' WHERE id = ?1";
            assert_eq!(case.core.db().execute(title, [id.as_str()]).unwrap(), 1);
        } else {
            super::super::super::choice::choose(&case.core, id, &case.other);
        }
        let asked = || [asked_who(&case.own), asked_who(&case.other)];
        let before = asked();
        *case.answer.lock().unwrap() = Some("claude.ai");
        assert!(
            gate.parks_within(BOUND),
            "{road:?}: it does not choose again"
        );
        let args = ended_by(op, &role);
        ok(&meanwhile(person, op, args, "the stop waits for the start").await);
        gate.open();

        let answer = waits.ends(&case).await;
        assert_eq!(
            answer["error"]["code"], refusal,
            "the start goes on after {op}, {road:?}: {answer}"
        );
        assert_eq!(asked(), before, "{road:?}: asked for nothing");
        case.nobody_launched();
    }
}
