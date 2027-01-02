//! Linked-key admission and settlement through the dispatcher and the real store.

use std::io::Write;

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

use super::*;

const MODEL: &str = "claude-opus-5-6";
const RESPONSE: &str = "busy-settlement-response";

pub(super) async fn linked_claude(core: &Core, owner: &mut Client) -> Account {
    linked_claude_with_vendor(core, owner).await.0
}

async fn linked_claude_with_vendor(core: &Core, owner: &mut Client) -> (Account, TcpListener) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin =
        reqwest::Url::parse(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
    core.service()
        .accounts
        .model_catalogs
        .key_vendor
        .set(origin)
        .expect("one stand-in for the account's vendor");

    let synthetic = format!("stand-in-{}", Uuid::now_v7());
    let add = owner.mutation(
        "account.key_add",
        json!({"client":"claude_code", "key":synthetic, "label":"Spending fixture"}),
        Uuid::now_v7(),
    );
    let (answer, ()) = tokio::time::timeout(BOUND, async {
        tokio::join!(add, answer_claude_models(&listener, &synthetic))
    })
    .await
    .expect("key add and its vendor check must finish");
    (
        Account::from_response(&answer, AccountClient::ClaudeCode),
        listener,
    )
}

async fn answer_claude_models(listener: &TcpListener, synthetic: &str) {
    let expected = format!("x-api-key: {synthetic}");
    let (mut peer, _) = listener.accept().await.unwrap();
    let mut request = Vec::new();
    let mut buffer = [0; 1024];
    while !request.ends_with(b"\r\n\r\n") {
        let count = peer.read(&mut buffer).await.unwrap();
        assert!(count > 0 && request.len() + count < 8192);
        request.extend_from_slice(&buffer[..count]);
    }
    assert!(request.starts_with(b"GET /v1/models?limit=100 HTTP/1.1\r\n"));
    assert!(
        String::from_utf8_lossy(&request)
            .lines()
            .any(|line| line == expected),
        "the stand-in must receive the submitted synthetic key"
    );
    let body = json!({
        "data": [{"type":"model", "id":MODEL, "display_name":"Claude Opus 5.6"}],
        "has_more": false,
    })
    .to_string();
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    peer.write_all(response.as_bytes()).await.unwrap();
}

pub(super) async fn turn_spending_on(
    owner: &mut Client,
    account: &Account,
    amount_minor: u64,
    expected_revision: u64,
) {
    let answer = owner
        .mutation(
            "account.spending_set",
            json!({
                "account_id": account.id,
                "on": true,
                "limit": {"amount_minor":amount_minor, "currency":"USD", "period":"month"},
                "expected_revision": expected_revision,
                "confirm_spend": true,
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(
        answer["ok"], true,
        "an owner must be able to enable the limit on the synthetic key: {answer}"
    );
    assert_eq!(answer["result"]["account"]["spending"]["on"], true);
}

pub(super) async fn start_line(
    owner: &mut Client,
    project: &str,
    account: &Account,
    role: &str,
) -> Value {
    owner
        .mutation(
            "agent.start",
            json!({
                "project_id": project,
                "role": {"key":role, "title":role},
                "client":"claude_code",
                "account_id":account.id,
                "model":MODEL,
                "cwd":{"kind":"project"},
                "control":{"set":"worker"},
            }),
            Uuid::now_v7(),
        )
        .await
}

pub(super) async fn spending(owner: &mut Client, account: &Account) -> Value {
    let reply = owner.req("account.list", json!({})).await;
    let row = ok(&reply)["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == account.id)
        .expect("the spending account has not been removed");
    row["spending"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_owner_can_enable_or_raise_spending_with_current_consent() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let account = linked_claude(&core, &mut owner).await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    let (running, launch) = core
        .launch(
            &mut owner,
            &pair.project,
            &pair.first.id,
            "worker",
            "worker",
        )
        .await;
    let mut worker = verified_claude(&core, &running["terminal"], &launch, false).await;

    let args = |revision, amount, consent| {
        json!({
            "account_id": account.id, "expected_revision": revision, "on": true,
            "limit": {"amount_minor":amount, "currency":"USD", "period":"month"},
            "confirm_spend": consent,
        })
    };
    let denied = worker
        .mutation("account.spending_set", args(0, 2000, true), Uuid::now_v7())
        .await;
    assert_eq!(denied["error"]["code"], "permission_denied", "{denied}");
    let missing = owner
        .mutation("account.spending_set", args(0, 2000, false), Uuid::now_v7())
        .await;
    assert_eq!(
        missing["error"]["details"]["reason"], "spending_consent_required",
        "{missing}"
    );
    turn_spending_on(&mut owner, &account, 2000, 0).await;

    let id = Uuid::now_v7();
    let lower = args(1, 1500, false);
    let saved = owner
        .mutation("account.spending_set", lower.clone(), id)
        .await;
    assert_eq!(ok(&saved)["account"]["spending"]["revision"], 2);
    assert_eq!(
        ok(&owner.mutation("account.spending_set", lower, id).await),
        ok(&saved)
    );
    let stale = owner
        .mutation("account.spending_set", args(1, 3000, true), Uuid::now_v7())
        .await;
    assert_eq!(
        stale["error"]["details"]["reason"], "stale_revision",
        "{stale}"
    );
    let raise = owner
        .mutation("account.spending_set", args(2, 3000, false), Uuid::now_v7())
        .await;
    assert_eq!(
        raise["error"]["details"]["reason"], "spending_consent_required",
        "{raise}"
    );
    let denied = worker
        .mutation("account.spending_set", args(2, 3000, true), Uuid::now_v7())
        .await;
    assert_eq!(denied["error"]["code"], "permission_denied", "{denied}");
    let current = spending(&mut owner, &account).await;
    assert_eq!(current["revision"], 2);
    assert_eq!(current["limit"]["amount_minor"], 1500);
    turn_spending_on(&mut owner, &account, 3000, 2).await;

    // Saved spending opens no start yet.
    let start = start_line(&mut owner, &pair.project, &account, "on-the-key").await;
    assert_eq!(start["error"]["code"], "account_unusable", "{start}");
    assert_eq!(
        start["error"]["details"]["reason"], "key_spending_off",
        "{start}"
    );
    assert_no_launch(&core);
    linked_key_roads::assert_no_key_handed_out(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replacing_the_key_switches_spending_off_with_the_new_binding() {
    check_consent_after_key_change(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_and_adding_the_key_again_needs_fresh_spending_consent() {
    check_consent_after_key_change(true).await;
}

async fn check_consent_after_key_change(remove_first: bool) {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("key-change");
    let (account, vendor) = linked_claude_with_vendor(&core, &mut owner).await;
    turn_spending_on(&mut owner, &account, 2000, 0).await;
    let revision = if remove_first {
        let removed = owner
            .mutation(
                "account.key_remove",
                json!({"account_id":account.id}),
                Uuid::now_v7(),
            )
            .await;
        let view = &ok(&removed)["account"];
        assert_eq!(view["key"]["state"], "missing", "{view}");
        assert_eq!(view["spending"]["on"], false, "{view}");
        3
    } else {
        2
    };
    let response = replace_linked_key(&mut owner, &account, &vendor).await;
    let replacing = &ok(&response)["account"]["spending"];
    assert_eq!(replacing["on"], false, "{replacing}");
    assert_eq!(replacing["revision"], revision);
    assert_eq!(replacing["replaced"], !remove_first);
    assert_eq!(replacing["limit"]["amount_minor"], 2000);

    core.restart();
    let mut owner = core.owner().await;
    let after_restart = spending(&mut owner, &account).await;
    assert_eq!(after_restart["on"], false, "{after_restart}");
    assert_eq!(after_restart["revision"], revision);
    assert_eq!(after_restart["replaced"], !remove_first);
    let lower_without_consent = owner
        .mutation(
            "account.spending_set",
            json!({
                "account_id":account.id, "expected_revision":revision, "on":true,
                "limit":{"amount_minor":1500, "currency":"USD", "period":"month"},
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(
        lower_without_consent["error"]["details"]["reason"], "spending_consent_required",
        "{lower_without_consent}"
    );
    let start = start_line(&mut owner, &project, &account, "after-key-change").await;
    let reason = if remove_first {
        "key_spending_off"
    } else {
        "key_spending_replaced"
    };
    assert_eq!(start["error"]["details"]["reason"], reason, "{start}");
    let old_consent = owner
        .mutation(
            "account.spending_set",
            json!({
                "account_id":account.id, "expected_revision":1, "on":true, "confirm_spend":true,
                "limit":{"amount_minor":2000, "currency":"USD", "period":"month"},
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(
        old_consent["error"]["details"]["reason"], "stale_revision",
        "{old_consent}"
    );
    turn_spending_on(&mut owner, &account, 2000, revision).await;
    assert_no_launch(&core);
}

async fn replace_linked_key(owner: &mut Client, account: &Account, vendor: &TcpListener) -> Value {
    let synthetic = format!("stand-in-replacement-{}", Uuid::now_v7());
    let id = Uuid::now_v7();
    let replacement = owner.mutation(
        "account.key_replace",
        json!({"account_id":account.id, "key":synthetic}),
        id,
    );
    let (response, ()) = tokio::time::timeout(BOUND, async {
        tokio::join!(replacement, answer_claude_models(vendor, &synthetic))
    })
    .await
    .expect("replacement reaches the synthetic vendor");
    response
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replacing_a_key_without_spending_does_not_create_a_policy() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("key-never-enabled");
    let (account, vendor) = linked_claude_with_vendor(&core, &mut owner).await;

    let response = replace_linked_key(&mut owner, &account, &vendor).await;
    assert!(
        ok(&response)["account"].get("spending").is_none(),
        "{response}"
    );
    assert!(spending(&mut owner, &account).await.is_null());
    let start = start_line(&mut owner, &project, &account, "key-never-enabled").await;
    assert_eq!(
        start["error"]["details"]["reason"], "key_spending_off",
        "{start}"
    );
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replacing_a_key_the_owner_switched_off_keeps_the_plain_off_reason() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("key-already-off");
    let (account, vendor) = linked_claude_with_vendor(&core, &mut owner).await;
    turn_spending_on(&mut owner, &account, 2000, 0).await;
    let terms = json!({
        "account_id":account.id, "expected_revision":1, "on":false,
        "limit":{"amount_minor":2000, "currency":"USD", "period":"month"},
    });
    let off = owner
        .mutation("account.spending_set", terms.clone(), Uuid::now_v7())
        .await;
    assert_eq!(ok(&off)["account"]["spending"]["on"], false, "{off}");

    let response = replace_linked_key(&mut owner, &account, &vendor).await;
    let policy = &ok(&response)["account"]["spending"];
    assert_eq!(policy["on"], false, "{policy}");
    assert_eq!(policy["replaced"], false, "{policy}");
    assert_eq!(policy["revision"], 3);
    assert_eq!(policy["limit"]["amount_minor"], 2000);
    let start = start_line(&mut owner, &project, &account, "key-already-off").await;
    assert_eq!(
        start["error"]["details"]["reason"], "key_spending_off",
        "{start}"
    );

    let mut enable = terms;
    enable["on"] = json!(true);
    enable["expected_revision"] = json!(3);
    let unconfirmed = owner
        .mutation("account.spending_set", enable, Uuid::now_v7())
        .await;
    assert_eq!(
        unconfirmed["error"]["details"]["reason"], "spending_consent_required",
        "{unconfirmed}"
    );
    assert_no_launch(&core);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_policy_for_an_old_entry_does_not_authorize_a_lower_limit_on_the_new_one() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let account = linked_claude(&core, &mut owner).await;
    turn_spending_on(&mut owner, &account, 2000, 0).await;
    // Isolate the admission check by giving the enabled policy a stale entry
    // reference without going through the replacement that would disable it.
    core.db()
        .execute(
            "UPDATE account_spending SET key_slot = ?2 WHERE account_id = ?1",
            params![account.id, Uuid::now_v7().to_string()],
        )
        .unwrap();
    let attempt = owner
        .mutation(
            "account.spending_set",
            json!({
                "account_id":account.id, "expected_revision":1, "on":true,
                "limit":{"amount_minor":1500, "currency":"USD", "period":"month"}
            }),
            Uuid::now_v7(),
        )
        .await;
    assert_eq!(
        attempt["error"]["details"]["reason"], "spending_consent_required",
        "{attempt}"
    );
    let policy = spending(&mut owner, &account).await;
    assert_eq!(policy["revision"], 1);
    assert_eq!(policy["limit"]["amount_minor"], 2000);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_projects_cannot_reserve_the_same_last_room_on_one_key() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let mut second_owner = core.owner().await;
    let left = core.project("first-project");
    let right = core.project("second-project");
    let account = linked_claude(&core, &mut owner).await;
    turn_spending_on(&mut owner, &account, 300, 0).await;

    let left_gate = crate::pty::tests_hook::park_spending_start_of(&left);
    let right_gate = crate::pty::tests_hook::park_spending_start_of(&right);
    let booking = tokio::task::spawn_blocking(move || {
        let left_ready = left_gate.parks_within(BOUND);
        let right_ready = right_gate.parks_within(BOUND);
        left_gate.open();
        right_gate.open();
        [left_ready, right_ready]
    });
    let (first, second, parked) = tokio::join!(
        start_line(&mut owner, &left, &account, "first"),
        start_line(&mut second_owner, &right, &account, "second"),
        booking,
    );
    assert_eq!(
        parked.unwrap(),
        [true, true],
        "both starts must see room before either books it"
    );
    if first["ok"] == true && second["ok"] == true {
        last_launch(&core);
        last_launch(&core);
        panic!("two agents launched on the same last room: {first}; {second}");
    }
    assert_ne!(
        first["ok"], second["ok"],
        "one start must take the last room and the other must be refused: {first}; {second}"
    );
    let (granted, refused) = if first["ok"] == true {
        (&first, &second)
    } else {
        (&second, &first)
    };
    ok(granted);
    assert_eq!(refused["error"]["code"], "account_unusable", "{refused}");
    assert_eq!(
        refused["error"]["details"]["reason"], "spend_held",
        "{refused}"
    );
    last_launch(&core);
    assert_no_launch(&core);

    let view = spending(&mut owner, &account).await;
    // ceil cents of (200,000 × $5 cache write + 32,000 × $20 output) / 1,000,000.
    assert_eq!(view["held"], 164, "{view}");
    assert_eq!(view["spent"], 0, "{view}");
    assert_eq!(view["lines"].as_array().unwrap().len(), 1, "{view}");
    assert_eq!(refused["error"]["details"]["held"], 164, "{refused}");
    assert_eq!(refused["error"]["details"]["needed"], 164, "{refused}");
}

fn usage_count(core: &Core) -> i64 {
    core.db()
        .query_row(
            "SELECT COUNT(*) FROM usage_records WHERE client = 'claude_code' AND record_id = ?1",
            [RESPONSE],
            |row| row.get(0),
        )
        .unwrap()
}

fn usage_cursor(core: &Core, terminal: &Value) -> Option<i64> {
    core.db()
        .query_row(
            "SELECT max(read_bytes) FROM adapter_cursors WHERE terminal_id = ?1 AND generation = ?2",
            params![terminal["id"].as_str(), terminal["generation"].as_i64()],
            |row| row.get(0),
        )
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn busy_final_settlement_keeps_its_reservation_and_books_the_response_once_after_restart() {
    busy_settlement(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_that_grows_across_a_restart_is_booked_once_at_its_final_count() {
    busy_settlement(true).await;
}

async fn busy_settlement(first_snapshot: bool) {
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("project");
    let account = linked_claude(&core, &mut owner).await;
    turn_spending_on(&mut owner, &account, 200, 0).await;

    let response = start_line(&mut owner, &project, &account, "worker").await;
    let terminal = &ok(&response)["terminal"];
    let launch = last_launch(&core);
    let _peer = verified_claude(&core, terminal, &launch, false).await;
    let before = spending(&mut owner, &account).await;
    assert_eq!(before["held"], 164);
    assert_eq!(before["spent"], 0);
    let path = transcript(&launch);
    let mut entry = json!({
        "type":"assistant",
        "timestamp":timestamp(now()),
        "sessionId":launch.session,
        "message":{
            "id":RESPONSE,
            "role":"assistant",
            "model":MODEL,
            "stop_reason":"end_turn",
            "usage":{"input_tokens":3000, "output_tokens":30000},
        },
    });
    let append = |entry: &Value| {
        let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(file, "{entry}").unwrap();
        i64::try_from(file.metadata().unwrap().len()).unwrap()
    };
    if first_snapshot {
        // The unfinished snapshot is synthetic. Our captured Claude transcript
        // repeats a completed message with the same token counts.
        entry["message"]["stop_reason"] = Value::Null;
        entry["message"]["usage"]["output_tokens"] = json!(1000);
        let observed = append(&entry);
        wait("the reader reaches the preliminary count", || {
            usage_cursor(&core, terminal).filter(|cursor| *cursor >= observed)
        })
        .await;
        assert_eq!(
            usage_count(&core),
            0,
            "a growing message is not counted yet"
        );
        let pending = spending(&mut owner, &account).await;
        assert_eq!(pending["held"], 164, "{pending}");
        assert_eq!(pending["spent"], 0, "{pending}");
        entry["message"]["stop_reason"] = json!("end_turn");
        entry["message"]["usage"]["output_tokens"] = json!(30000);
    }
    let cursor_before = usage_cursor(&core, terminal);
    let service = core.service();
    service.pty.begin_stop();
    let writer = core.db();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    append(&entry);
    let stop_service = service.clone();
    let stop = tokio::task::spawn_blocking(move || stop_service.pty.stop_all(&stop_service));
    wait("the final usage write met the busy database", || {
        core.trace
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|event| event.stage == Stage::Core("adapter.usage.drain_failed"))
            .then_some(())
    })
    .await;
    tokio::time::timeout(BOUND, stop)
        .await
        .expect("the busy final write returns within its bound")
        .unwrap();

    // The external writer still holds the lock. A failed attempt must commit no partial accounting.
    assert_eq!(usage_count(&core), 0);
    assert_eq!(usage_cursor(&core, terminal), cursor_before);
    let busy = spending(&mut owner, &account).await;
    assert_eq!(busy["held"], before["held"], "{busy}");
    assert_eq!(busy["spent"], before["spent"], "{busy}");
    drop(service);

    core.restart();
    start_reaches(&core, "store.locked", BOUND).await;
    let reserved: i64 = core
        .db()
        .query_row(
            "SELECT coalesce(sum(amount_minor), 0) FROM spending_holds WHERE account_id = ?1",
            [&account.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        reserved, 164,
        "the held store still reserves the full response at boot"
    );
    assert_eq!(usage_count(&core), 0);
    assert_eq!(usage_cursor(&core, terminal), cursor_before);
    writer.execute_batch("ROLLBACK").unwrap();
    drop(core.owner().await);
    wait("the pending response is accounted for", || {
        (usage_count(&core) == 1).then_some(())
    })
    .await;
    let mut owner = core.owner().await;
    let settled = spending(&mut owner, &account).await;
    assert_eq!(settled["held"], 0, "{settled}");
    // ceil cents of (3,000 × $4 input + 30,000 × $20 output) / 1,000,000 = 62.
    assert_eq!(settled["spent"], 62, "{settled}");
    let cursor_settled = usage_cursor(&core, terminal);
    assert!(cursor_settled > cursor_before);
    core.restart();
    let mut owner = core.owner().await;
    let again = spending(&mut owner, &account).await;
    assert_eq!(usage_count(&core), 1);
    assert_eq!(again["spent"], 62);
    assert_eq!(again["held"], 0);
    assert_eq!(usage_cursor(&core, terminal), cursor_settled);
    let refused = start_line(&mut owner, &project, &account, "another").await;
    assert_eq!(
        refused["error"]["details"]["reason"], "spend_limit",
        "{refused}"
    );
    assert_eq!(refused["error"]["details"]["spent"], 62, "{refused}");
    assert_eq!(refused["error"]["details"]["held"], 0, "{refused}");
    assert_no_launch(&core);

    turn_spending_on(&mut owner, &account, 226, 1).await;
    let admitted = start_line(&mut owner, &project, &account, "another").await;
    ok(&admitted);
    last_launch(&core);
    let after = spending(&mut owner, &account).await;
    assert_eq!(after["spent"], 62);
    assert_eq!(after["held"], 164);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_a_project_keeps_its_charges_and_set_aside_money_on_the_account() {
    use crate::store::spending::{Caps, Hold, Line, ResponseCharge, Scope, Totals};
    use crate::wire::accounts::{AccountSpendCap, SpendPeriod};

    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("removed-project");
    let account =
        Account::register(&core, &mut owner, "paid", AccountClient::ClaudeCode, true).await;
    let at = now();
    let line = Line {
        terminal_id: "spent-terminal",
        generation: 1,
        id: "main",
    };
    {
        let mut connection = core.db();
        let tx = connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap();
        let cap = AccountSpendCap {
            amount_minor: 300,
            currency: "USD".into(),
            period: SpendPeriod::Month,
        };
        let booked = Hold {
            line,
            account_id: &account.id,
            key_slot: None,
            project_id: Some(&project),
            task_id: None,
            model: MODEL,
            amount_minor: 164,
            created_at: at,
        };
        assert_eq!(
            crate::store::spending::reserve(
                &tx,
                &booked,
                &Caps {
                    account: &cap,
                    project: None,
                    task: None
                },
            )
            .unwrap(),
            None
        );
        tx.execute(
            "INSERT INTO usage_records (client, session_id, record_id, counted_at)
             VALUES ('claude_code', 'session', ?1, ?2)",
            params![RESPONSE, at],
        )
        .unwrap();
        crate::store::spending::book_charge(
            &tx,
            line,
            &ResponseCharge {
                client: "claude_code",
                session_id: "session",
                record_id: RESPONSE,
                amount_minor: 62,
                at,
            },
        )
        .unwrap();
        tx.commit().unwrap();
    }

    let answer = owner
        .mutation(
            "project.remove",
            json!({"project_id": project}),
            Uuid::now_v7(),
        )
        .await;
    ok(&answer);
    let connection = core.db();
    let removed: Option<i64> = connection
        .query_row(
            "SELECT removed_at FROM projects WHERE id = ?1",
            [&project],
            |row| row.get(0),
        )
        .unwrap();
    assert!(removed.is_some());
    assert_eq!(
        crate::store::spending::totals(
            &connection,
            &account.id,
            Scope::Account,
            &SpendPeriod::Month,
            at
        )
        .unwrap(),
        Totals {
            spent: 62,
            held: 164
        }
    );
}
