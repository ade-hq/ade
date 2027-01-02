//! Linked-key admission and settlement through the dispatcher and the real store.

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
