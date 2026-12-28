//! What the tab of an agent that adehq stopped at a bound of the person's is told
//! (docs/contracts/core-ipc.md, `limit_goes_on`): the ceiling of the account, the project's share of
//! a week or of five hours, and the maximum of an overflow account.
use super::*;
use crate::{
    store::account_plan::{AccountOverflowEntry, AccountPlan, AccountPlanEntry, OverflowMaximum},
    wire::accounts::AccountProjectEntry,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bound {
    Ceiling,
    Week,
    FiveHours,
    Overflow,
}

const BOUNDS: [Bound; 4] = [
    Bound::Ceiling,
    Bound::Week,
    Bound::FiveHours,
    Bound::Overflow,
];

impl Bound {
    fn gate(self) -> &'static str {
        match self {
            Self::Ceiling => "ceiling",
            Self::Week => "project_share",
            Self::FiveHours => "five_hour_share",
            Self::Overflow => "overflow_maximum",
        }
    }

    /// The person sets the bound on the first account or takes it away, and the second one only
    /// stands in the plan: it moves nobody. The open tabs hear of it as from the settings.
    async fn set(self, core: &Core, owner: &mut Client, pair: &Pair, limit: Option<u8>) {
        let entry = |account: &Account| AccountPlanEntry {
            account: AccountProjectEntry {
                account_id: account.id.clone(),
                client: Some(account.client),
                spend_cap: None,
            },
            limit_share_percent: None,
            five_hour_share_percent: None,
        };
        let mut first = entry(&pair.first);
        let mut overflow = Vec::new();
        match self {
            Self::Ceiling => {}
            Self::Week => first.limit_share_percent = limit,
            Self::FiveHours => first.five_hour_share_percent = limit,
            Self::Overflow => overflow.push(AccountOverflowEntry {
                account_id: pair.first.id.clone(),
                client: Some(pair.first.client),
                maximum: limit.map(|max_percent| OverflowMaximum {
                    window: "five_hour".into(),
                    max_percent,
                }),
            }),
        }
        let mut allowed = vec![entry(&pair.second)];
        if overflow.is_empty() {
            allowed.insert(0, first);
        }
        let plan = AccountPlan {
            accounts: None,
            auto_move: false,
            allowed,
            overflow,
        };
        {
            let store = store(core);
            let mut db = store.lock().unwrap();
            let revision = db.project_account_plan(&pair.project).unwrap().revision;
            db.replace_account_plan(&pair.project, revision, plan)
                .unwrap();
        }
        let service = core.service();
        let scope = GateScope::Project(pair.project.clone());
        let checked = move || service.pty.test_enforce_gate_scope(&service, scope);
        tokio::task::spawn_blocking(checked).await.unwrap();
        // A changed ceiling reaches the tabs by this request alone.
        let ceiling = limit.filter(|_| self == Self::Ceiling);
        let change = json!({"account_id": pair.first.id, "limit_ceiling_percent": ceiling});
        ok(&owner.req("account.update", change).await);
    }
}

/// Both windows of the first account at this use, asked for at this time.
fn reads(core: &Core, pair: &Pair, used: u8, at: i64) {
    let window = |name: &str, minutes: i64| {
        json!({"name": name, "used_percent": used, "window_minutes": minutes, "reached": false,
            "resets_at": timestamp(now() + 3 * HOUR)})
    };
    let reading = json!({"source": "claude_usage_control", "read_at": timestamp(at),
        "asked_at": at, "verdict": "room",
        "windows": [window("five_hour", 300), window("seven_day", 10_080)]});
    let stored = "INSERT INTO account_readings (account_id, reading, read_at) VALUES (?1, ?2, ?3)
                  ON CONFLICT(account_id) DO UPDATE
                  SET reading = excluded.reading, read_at = excluded.read_at";
    let stored = under_lock(core, || {
        core.db()
            .execute(stored, params![pair.first.id, reading.to_string(), at])
    });
    assert_eq!(stored.unwrap(), 1);
}

/// The agent has stopped at this bound with this much used. `recovery`: the core brings it back.
async fn stopped_at(
    bound: Bound,
    (limit, used): (u8, u8),
    recovery: bool,
) -> (Core, Client, Pair, Worker) {
    let (core, mut owner, pair, worker) = team().await;
    recovers(&core, &mut owner, &worker, recovery).await;
    reads(&core, &pair, used, now());
    bound.set(&core, &mut owner, &pair, Some(limit)).await;
    check_gates(&core, &pair.project);
    stopped(&core, &worker.started["terminal"]).await;
    (core, owner, pair, worker)
}

async fn tab_at_bound(client: &mut Client, pair: &Pair, worker: &Worker, bound: Bound) -> Value {
    let listed = client
        .req("terminal.list", json!({"project_id": pair.project}))
        .await;
    let tabs = ok(&listed)["terminals"].as_array().unwrap();
    let tab = tabs
        .iter()
        .find(|tab| tab["id"] == worker.started["terminal"]["id"])
        .unwrap();
    assert_eq!(tab["agent"]["gate_stop"]["gate"], bound.gate(), "{tab}");
    tab.clone()
}

/// What the tab says beside the stop: whether anything starts the agent, whether there is room
/// again, and whether the bound is gone.
fn answer(tab: &Value) -> [Value; 3] {
    ["limit_goes_on", "limit_room", "bound_lifted"].map(|name| tab[name].clone())
}

fn only_the_person() -> [Value; 3] {
    [json!(false), Value::Null, Value::Null]
}

fn has_room() -> [Value; 3] {
    [json!(false), json!(true), Value::Null]
}

fn is_lifted() -> [Value; 3] {
    [json!(false), Value::Null, json!(true)]
}

/// The answers of every update of this tab up to now.
async fn answers(window: &mut Client, terminal: &Value) -> Vec<[Value; 3]> {
    window.id += 1;
    let id = window.id;
    window
        .send(&json!({"t":"req", "id":id, "op":"core.status", "args":{}}))
        .await;
    let mut answers = Vec::new();
    loop {
        let frame = window.read().await;
        if frame["id"] == id {
            ok(&frame);
            return answers;
        }
        let tab = &frame["data"]["terminal"];
        if frame["name"] == "terminal.updated" && tab["id"] == terminal["id"] {
            answers.push(answer(tab));
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_tab_at_a_bound_says_that_only_the_person_starts_the_agent() {
    for bound in BOUNDS {
        let (core, mut owner, pair, worker) = stopped_at(bound, (50, 60), false).await;
        let mut window = window_with_limit_answer(&core).await;
        let tab = tab_at_bound(&mut window, &pair, &worker, bound).await;
        assert_eq!(answer(&tab), only_the_person(), "{bound:?}: {tab}");
        assert!(tab["agent"]["gate_stop"]["resets_at"].is_string(), "{tab}");
        let without = tab_at_bound(&mut owner, &pair, &worker, bound).await;
        assert_eq!(
            answer(&without),
            [Value::Null, Value::Null, Value::Null],
            "a window without the feature: {without}"
        );
    }
}

/// A ceiling or a share of nothing is no use of anything, and no reset ends it. A maximum of nothing
/// is passed by the first use, and the reset ends that.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_tab_at_a_bound_of_nothing_names_a_reset_only_for_an_overflow_account() {
    for bound in BOUNDS {
        let (core, _owner, pair, worker) = stopped_at(bound, (0, 3), false).await;
        let mut window = window_with_limit_answer(&core).await;
        let tab = tab_at_bound(&mut window, &pair, &worker, bound).await;
        assert_eq!(answer(&tab), only_the_person(), "{bound:?}: {tab}");
        let stop = &tab["agent"]["gate_stop"];
        assert_eq!(stop["limit_percent"], 0, "{bound:?}: {stop}");
        assert_eq!(
            stop["resets_at"].is_string(),
            bound == Bound::Overflow,
            "{bound:?}: {stop}"
        );
    }
}

/// Room counts only from the stop on. Then the person raises the bound, or takes it away.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_tab_at_a_bound_says_when_there_is_room_and_when_the_bound_is_gone() {
    for bound in BOUNDS {
        let (core, mut owner, pair, worker) = stopped_at(bound, (50, 60), false).await;
        let mut window = window_with_limit_answer(&core).await;
        let ended = ended_at(&core, &worker);
        for (read, says) in [(ended - 1, only_the_person()), (ended + 1, has_room())] {
            reads(&core, &pair, 20, read);
            let tab = tab_at_bound(&mut window, &pair, &worker, bound).await;
            assert_eq!(
                answer(&tab),
                says,
                "{bound:?}, room that was read {} ms after the stop",
                read - ended
            );
        }
        reads(&core, &pair, 60, ended + 2);
        for (limit, says) in [
            (Some(50), only_the_person()),
            // The new one holds the account as well: the tab must not go on naming the old one.
            (Some(55), is_lifted()),
            (Some(70), is_lifted()),
            (None, is_lifted()),
        ] {
            bound.set(&core, &mut owner, &pair, limit).await;
            let tab = tab_at_bound(&mut window, &pair, &worker, bound).await;
            assert_eq!(
                answer(&tab),
                says,
                "{bound:?} set to {limit:?} at 60 percent"
            );
        }
    }
}

/// Event: the tab is open while the person raises the bound in the settings.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_open_tab_at_a_bound_hears_that_the_bound_is_gone() {
    for bound in BOUNDS {
        let (core, mut owner, pair, worker) = stopped_at(bound, (50, 60), false).await;
        let mut events = limit_tab_events(&core).await;
        let terminal = &worker.started["terminal"];
        bound.set(&core, &mut owner, &pair, Some(70)).await;
        assert_eq!(
            answers(&mut events, terminal).await,
            [is_lifted()],
            "{bound:?} raised"
        );
        bound.set(&core, &mut owner, &pair, Some(80)).await;
        assert_eq!(
            answers(&mut events, terminal).await,
            Vec::<[Value; 3]>::new(),
            "{bound:?} raised again"
        );
    }
}

/// Event: another session of the account draws its status line while the tab is open. The first one
/// says the same room as the reading from before the stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_open_tab_at_a_bound_hears_of_room_from_a_status_line() {
    for bound in [Bound::Ceiling, Bound::Overflow] {
        let (core, _owner, pair, worker) = stopped_at(bound, (50, 60), false).await;
        let mut events = limit_tab_events(&core).await;
        let terminal = &worker.started["terminal"];
        let mut last = ended_at(&core, &worker);
        for (used, heard) in [
            (20, vec![has_room()]),
            (21, vec![]),
            (60, vec![only_the_person()]),
        ] {
            wait("a later moment", || (now() > last).then_some(())).await;
            last = now();
            status_line(&core, &pair.first, terminal, used, last);
            assert_eq!(
                answers(&mut events, terminal).await,
                heard,
                "{bound:?} after a status line with {used} percent"
            );
        }
    }
}

/// The recovery starts the agent after the reset: the person is asked for nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_tab_at_a_bound_asks_nobody_where_the_recovery_starts_the_agent() {
    for bound in BOUNDS {
        let (core, _owner, pair, worker) = stopped_at(bound, (50, 60), true).await;
        let mut window = window_with_limit_answer(&core).await;
        let tab = tab_at_bound(&mut window, &pair, &worker, bound).await;
        assert_eq!(
            answer(&tab),
            [json!(true), Value::Null, Value::Null],
            "{bound:?}: {tab}"
        );
    }
}
