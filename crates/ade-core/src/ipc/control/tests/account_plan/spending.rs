//! Linked-key admission and settlement through the dispatcher and the real store.

use std::io::Write;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

use super::*;

const MODEL: &str = "claude-haiku-5-5";
const RESPONSE: &str = "busy-settlement-response";

async fn linked_claude(core: &Core, owner: &mut Client) -> Account {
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
    let expected = format!("x-api-key: {synthetic}");
    let vendor = async {
        let (mut peer, _) = listener.accept().await.unwrap();
        let mut request = Vec::new();
        let mut buffer = [0; 1024];
        while !request.ends_with(b"\r\n\r\n") {
            let count = peer.read(&mut buffer).await.unwrap();
            assert!(count > 0 && request.len() + count < 8192);
            request.extend_from_slice(&buffer[..count]);
        }
        assert!(request.starts_with(b"GET /v1/models HTTP/1.1\r\n"));
        assert!(
            String::from_utf8_lossy(&request)
                .lines()
                .any(|line| line == expected),
            "the stand-in must receive the submitted synthetic key"
        );
        let body = json!({
            "data": [{"type":"model", "id":MODEL, "display_name":"Claude Haiku 5.5"}],
            "has_more": false,
        })
        .to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        peer.write_all(response.as_bytes()).await.unwrap();
    };
    let add = owner.mutation(
        "account.key_add",
        json!({"client":"claude_code", "key":synthetic, "label":"Spending fixture"}),
        Uuid::now_v7(),
    );
    let (answer, ()) = tokio::time::timeout(BOUND, async { tokio::join!(add, vendor) })
        .await
        .expect("key add and its vendor check must finish");
    Account::from_response(&answer, AccountClient::ClaudeCode)
}

async fn turn_spending_on(owner: &mut Client, account: &Account, amount_minor: u64) {
    let answer = owner
        .mutation(
            "account.spending_set",
            json!({
                "account_id": account.id,
                "on": true,
                "limit": {"amount_minor":amount_minor, "currency":"USD", "period":"month"},
                "expected_revision": 0,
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

async fn start_line(owner: &mut Client, project: &str, account: &Account, role: &str) -> Value {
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

async fn spending(owner: &mut Client, account: &Account) -> Value {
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
async fn two_projects_cannot_reserve_the_same_last_room_on_one_key() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let mut second_owner = core.owner().await;
    let left = core.project("first-project");
    let right = core.project("second-project");
    let account = linked_claude(&core, &mut owner).await;
    // The contract's bounded Haiku response fits once under $0.30, but two do not.
    turn_spending_on(&mut owner, &account, 30).await;

    let (first, second) = tokio::join!(
        start_line(&mut owner, &left, &account, "first"),
        start_line(&mut second_owner, &right, &account, "second"),
    );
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
    let held = view["held"].as_u64().expect("one priced reservation");
    assert!((16..=30).contains(&held), "{view}");
    assert_eq!(view["spent"], 0, "{view}");
    assert_eq!(view["lines"].as_array().unwrap().len(), 1, "{view}");
    assert_eq!(refused["error"]["details"]["held"], held, "{refused}");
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
    let mut core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let project = core.project("project");
    let account = linked_claude(&core, &mut owner).await;
    turn_spending_on(&mut owner, &account, 500).await;

    let response = start_line(&mut owner, &project, &account, "worker").await;
    let terminal = &ok(&response)["terminal"];
    let launch = last_launch(&core);
    let _peer = verified_claude(&core, terminal, &launch, false).await;
    let before = spending(&mut owner, &account).await;
    assert!(before["held"].as_u64().is_some_and(|held| held > 0));
    assert_eq!(before["spent"], 0);
    let cursor_before = usage_cursor(&core, terminal);

    let service = core.service();
    service.pty.begin_stop();
    let writer = core.db();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    let path = transcript(&launch);
    let entry = json!({
        "type":"assistant",
        "timestamp":timestamp(now()),
        "sessionId":launch.session,
        "message":{
            "id":RESPONSE,
            "role":"assistant",
            "model":MODEL,
            "usage":{"input_tokens":3000, "output_tokens":30000},
        },
    });
    writeln!(
        fs::OpenOptions::new().append(true).open(path).unwrap(),
        "{entry}"
    )
    .unwrap();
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
    writer.execute_batch("ROLLBACK").unwrap();
    drop(service);

    core.restart();
    wait("the pending response is accounted for", || {
        (usage_count(&core) == 1).then_some(())
    })
    .await;
    let mut owner = core.owner().await;
    let settled = spending(&mut owner, &account).await;
    assert_eq!(settled["held"], 0, "{settled}");
    assert!(settled["spent"].as_u64().is_some_and(|spent| spent > 0));
    let cursor_settled = usage_cursor(&core, terminal);
    assert!(cursor_settled > cursor_before);
    core.restart();
    let mut owner = core.owner().await;
    let again = spending(&mut owner, &account).await;
    assert_eq!(usage_count(&core), 1);
    assert_eq!(again["spent"], settled["spent"]);
    assert_eq!(again["held"], 0);
    assert_eq!(usage_cursor(&core, terminal), cursor_settled);
    assert_no_launch(&core);
}
